use anyhow::{Context, Result, bail};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
fn complete(mut cmd: Command, seconds: u64) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().context("document converter unavailable")?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            bail!("document converter failed")
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("document conversion timed out")
        }
        thread::sleep(Duration::from_millis(60))
    }
}
fn marks(count: usize) -> Result<Vec<u8>> {
    // A4 print marks use PDF points from the lower-left origin. The page number uses a
    // standard PDF font so the overlay needs no additional font embedding or substitution.
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} >>",
            (0..count)
                .map(|n| format!("{} 0 R", 4 + 2 * n))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    for n in 0..count {
        let content = 5 + n * 2;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.303937 841.889764] /Resources << /Font << /F1 3 0 R >> >> /Contents {content} 0 R >>").into_bytes());
        let label = format!("- Seite {} von {count} -", n + 1);
        let label_width = label
            .chars()
            .map(|c| match c {
                ' ' => 0.278,
                '-' => 0.333,
                'S' => 0.667,
                'i' => 0.222,
                't' => 0.278,
                'v' => 0.5,
                _ => 0.556,
            })
            .sum::<f64>()
            * 6.5;
        let data = format!(
            "q 2 J 0.5882 0.5882 0.5882 RG 0.71 w 8.5 544.25 m 17.01 544.25 l S 8.5 420.95 m 25.51 420.95 l S 8.5 246.61 m 17.01 246.61 l S Q BT /F1 6.5 Tf 0.4706 0.4706 0.4706 rg {:.2} 16.48 Td ({label}) Tj ET",
            (595.28 - label_width) / 2.
        );
        objects
            .push(format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()).into_bytes());
    }
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj", i + 1)?;
        pdf.write_all(o)?;
        pdf.extend_from_slice(b"\nendobj\n")
    }
    let xref = pdf.len();
    write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1)?;
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?
    }
    write!(
        pdf,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    )?;
    Ok(pdf)
}
fn add_marks(path: &Path, dir: &Path) -> Result<Vec<u8>> {
    let count = Command::new(qpdf())
        .arg("--show-npages")
        .arg(path)
        .output()?;
    if !count.status.success() {
        bail!("invalid generated PDF")
    }
    let pages = std::str::from_utf8(&count.stdout)?
        .trim()
        .parse::<usize>()?;
    if !(1..=256).contains(&pages) {
        bail!("invalid letter page count")
    }
    let aids = dir.join("marks.pdf");
    fs::write(&aids, marks(pages)?)?;
    let result = dir.join("result.pdf");
    let mut cmd = Command::new(qpdf());
    cmd.arg(path)
        .arg("--overlay")
        .arg(aids)
        .arg("--")
        .arg(&result);
    complete(cmd, 5)?;
    Ok(fs::read(result)?)
}
fn qpdf() -> std::ffi::OsString {
    std::env::var_os("SNTIQ_QPDF").unwrap_or_else(|| "qpdf".into())
}
/// Convert through a running unoserver (`unoconvert - -`, bytes over stdin/stdout), as the
/// Python service did: the converter keeps its own sandbox and memory, no office process
/// is started per request.
fn unoconvert(program: &Path, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut child = Command::new(program)
        .args(["--convert-to", "pdf", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("document converter unavailable")?;
    let mut stdin = child.stdin.take().context("converter input")?;
    let input = bytes.to_vec();
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().context("converter output")?;
    let reader = thread::spawn(move || {
        let mut out = vec![];
        let _ = io::Read::read_to_end(&mut stdout, &mut out);
        out
    });
    let deadline = Instant::now() + Duration::from_secs(40);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("document conversion timed out")
        }
        thread::sleep(Duration::from_millis(60))
    };
    let _ = writer.join();
    let data = reader.join().map_err(|_| io::Error::other("converter output"))?;
    if !status.success() || !data.starts_with(b"%PDF") {
        bail!("document converter failed")
    }
    Ok(data)
}
pub fn convert(bytes: &[u8]) -> Result<Vec<u8>> {
    let program = std::env::var_os("SNTIQ_UNOCONVERT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/usr/bin/unoconvert".into());
    if program.exists() {
        let data = unoconvert(&program, bytes)?;
        let folder = TempDir::new()?;
        let path = folder.path().join("letter.pdf");
        fs::write(&path, &data)?;
        return Ok(add_marks(&path, folder.path()).unwrap_or(data));
    }
    let folder = TempDir::new()?;
    let dir = folder.path();
    let doc = dir.join("letter.docx");
    let out = dir.join("letter.pdf");
    fs::write(&doc, bytes)?;
    let profile = dir.join("profile");
    let profile = url::Url::from_directory_path(profile)
        .map_err(|_| io::Error::other("invalid temporary path"))?;
    let mut cmd =
        Command::new(std::env::var_os("SNTIQ_LIBREOFFICE").unwrap_or_else(|| "soffice".into()));
    cmd.env("SAL_USE_VCLPLUGIN", "svp")
        .arg(format!("-env:UserInstallation={profile}"))
        .args([
            "--headless",
            "--nologo",
            "--nodefault",
            "--norestore",
            "--convert-to",
            "pdf:writer_pdf_Export",
            "--outdir",
        ])
        .arg(dir)
        .arg(&doc);
    complete(cmd, 40)?;
    let data = fs::read(&out)?;
    if !data.starts_with(b"%PDF-") {
        bail!("invalid document conversion")
    }
    Ok(add_marks(&out, dir).unwrap_or(data))
}
