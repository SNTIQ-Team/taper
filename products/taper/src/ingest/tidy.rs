//! Contacts as one can use them. A few cards have a phone number in the field of the mail, "[at]" for "@", two mails in
//! one line, or "n.n" for a street. What cannot be read goes, since a letter would be sent there.
use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, params};
use std::sync::LazyLock;

fn mail(value: &str) -> Option<String> {
    static MAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}.!#$%&'*+/=?^_`{|}~-]+@(?:[\p{L}\p{N}-]+\.)+\p{L}{2,}$").unwrap());
    let written = value.replace("[at]", "@").replace("(at)", "@").replace("(@)", "@").replace("mailto:", "");
    written.split([';', ',']).map(|part| part.split_whitespace().collect::<String>()).find(|part| MAIL.is_match(part))
}
/// 115 is the number of the authorities, and shorter than any other.
fn number(value: &str) -> Option<String> {
    let digits = value.chars().filter(char::is_ascii_digit).count();
    (digits >= 6 || value.trim() == "115").then(|| value.trim().to_owned())
}
/// The institutions of the Union have B-1047 or L-2925.
fn postcode(value: &str) -> Option<String> {
    Some(value.trim().to_owned()).filter(|v| v != "00000" && v.bytes().any(|b| b.is_ascii_digit()))
}
fn street(value: &str) -> Option<String> {
    static NONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:n\.?\s?n\.?|k\.?\s?a\.?|unbekannt|keine\s+stra(?:ß|ss)e|x+|\W*)$").unwrap());
    Some(value.trim().to_owned()).filter(|v| !NONE.is_match(v))
}
/// A separate PVOG postbox field can be numeric. In a street field the
/// designation is mandatory. Never infer a number from free-form notes.
pub(crate) fn post_box(value: &str, bare_number: bool) -> Option<String> {
    static BOX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(postfach|pf\.?)\s*)?([0-9]+(?:\s+[0-9]+)*)$").unwrap()
    });
    let m = BOX.captures(value.trim())?;
    if !bare_number && m.get(1).is_none() {
        return None;
    }
    let digits = m[2].split_whitespace().collect::<Vec<_>>().join(" ");
    (digits.bytes().filter(u8::is_ascii_digit).count() <= 6
        && digits.bytes().any(|b| matches!(b, b'1'..=b'9')))
        .then(|| format!("Postfach {digits}"))
}

pub(super) fn contacts(db: &Connection) -> Result<usize> {
    let mut changed = 0;
    for (column, read) in [("email", mail as fn(&str) -> Option<String>), ("phone", number), ("fax", number), ("plz", postcode), ("street", street), ("city", |v| Some(v.trim().to_owned()).filter(|v| !v.is_empty()))] {
        let rows = db
            .prepare(&format!("SELECT id,{column} FROM authority WHERE {column} IS NOT NULL ORDER BY id"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
        for (id, value) in rows {
            let clean = read(&value);
            if clean.as_deref() != Some(value.as_str()) {
                db.prepare_cached(&format!("UPDATE authority SET {column}=?2 WHERE id=?1"))?.execute(params![id, clean])?;
                changed += 1;
            }
        }
    }
    // The address directory also places mailboxes in its street column.
    // Keep an explicit postal address and never geolocate a mailbox.
    let boxes = db
        .prepare("SELECT id,street FROM authority WHERE street LIKE 'Postfach%' OR street LIKE 'PF%' ORDER BY id")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, value) in boxes {
        if let Some(first) = post_box(&value, false) {
            changed += db.prepare_cached(
                "UPDATE authority SET street=NULL,lat=NULL,lon=NULL,postal_address=coalesce(
                     NULLIF(postal_address,''),?1||coalesce(', '||plz,'')||coalesce(', '||city,''))
                 WHERE id=?2",
            )?.execute(params![first, id])?;
        }
    }
    Ok(changed)
}

#[test]
fn move_post_boxes_out_of_visiting_addresses_without_erasing_other_mail() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE authority(id INTEGER PRIMARY KEY,street,plz,city,postal_address,email,phone,fax,lat,lon);
        INSERT INTO authority(street,plz,city,postal_address,lat,lon) VALUES
         ('Postfach 1455','18264','Güstrow',NULL,50,12),
         ('Postfach 1','18264','Güstrow','Postfach 22, 18264, Güstrow',NULL,NULL),
         ('Postfachstraße 22','18264','Güstrow',NULL,NULL,NULL);",
    ).unwrap();
    contacts(&db).unwrap();
    assert!(db.prepare("SELECT 1 FROM authority WHERE id=1 AND street IS NULL AND lat IS NULL AND lon IS NULL
        AND postal_address='Postfach 1455, 18264, Güstrow'").unwrap().exists([]).unwrap());
    assert!(db.prepare("SELECT 1 FROM authority WHERE id=2 AND street IS NULL
        AND postal_address='Postfach 22, 18264, Güstrow'").unwrap().exists([]).unwrap());
    assert!(db.prepare("SELECT 1 FROM authority WHERE id=3 AND street='Postfachstraße 22'").unwrap().exists([]).unwrap());
    assert_eq!(contacts(&db).unwrap(), 0);
}

#[test]
fn a_contact_can_be_used_or_is_left_out() {
    for (written, read) in [
        ("meldestelle[at]gemeinde-suelzetal.de", Some("meldestelle@gemeinde-suelzetal.de")), ("e.rode@grabfeld.de; a.schueler@grabfeld.de", Some("e.rode@grabfeld.de")), ("buergerbuero@wermel skirchen.de", Some("buergerbuero@wermelskirchen.de")),
        (" info@example.org ", Some("info@example.org")), ("Bürgerbüro@exämple.de", Some("Bürgerbüro@exämple.de")), ("07231 308-9651", None), ("m.frank@ulrichstein", None), ("Kontaktformular", None),
    ] {
        assert_eq!(mail(written).as_deref(), read, "{written}");
    }
    assert_eq!((number("+49"), number("02291"), number("115").as_deref(), number(" 0471 590-3719").as_deref()), (None, None, Some("115"), Some("0471 590-3719")));
    assert_eq!((postcode(" - "), postcode("88250 ").as_deref(), postcode("-----")), (None, Some("88250"), None));
    assert_eq!(postcode("L-2925").as_deref(), Some("L-2925"));
    assert_eq!(postcode("00000"), None);
    assert_eq!(street("Keine Straße"), None);
    assert_eq!(street("keine Strasse"), None);
    assert_eq!((street("n.n"), street(" - "), street("Nr. 5").as_deref(), street("K 4").as_deref(), street("Markt 1 ").as_deref()), (None, None, Some("Nr. 5"), Some("K 4"), Some("Markt 1")));
}
