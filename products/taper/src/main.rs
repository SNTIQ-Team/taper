mod platform;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use sntiq_taper::{ROUTES, query_scope, request};
use std::{
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tiny_http::Server;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    db: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Get {
        url: String,
    },
    Serve {
        #[arg(long, default_value_t = 8461)]
        port: u16,
    },
    BuildSources {
        #[arg(long)]
        snapshots: PathBuf,
        #[arg(long)]
        built_at: Option<String>,
    },
    Stdio,
}
fn get(db: &Path, url: &str) -> (u16, Value) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    request(db, path, query_scope(query))
}
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    mtime: i64,
    nanos: i64,
}
impl Stamp {
    fn read(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            nanos: meta.mtime_nsec(),
        })
    }
}
#[derive(Default)]
struct GraphCache {
    value: Mutex<Option<(Stamp, Arc<[u8]>)>>,
}
impl GraphCache {
    fn fetch(&self, db: &Path, query: &str) -> (u16, Arc<[u8]>, bool) {
        let scope = query_scope(query);
        let eligible = scope.as_object().is_some_and(|m| {
            m.iter()
                .all(|(k, v)| k == "v" && v.as_str().is_some_and(|v| v.chars().count() <= 16))
        });
        let build = || {
            let (code, graph) = request(db, "/graph", scope.clone());
            (code, Arc::<[u8]>::from(serde_json::to_vec(&graph).unwrap()))
        };
        if !eligible {
            let (code, body) = build();
            return (code, body, false);
        }
        let mut cached = self.value.lock().unwrap_or_else(|err| err.into_inner());
        let stamp = Stamp::read(db);
        if let Some((prev, body)) = cached.as_ref()
            && Some(prev) == stamp.as_ref()
        {
            return (200, body.clone(), true);
        }
        let (code, body) = build();
        if code == 200
            && let Some(stamp) = stamp
            && Stamp::read(db).as_ref() == Some(&stamp)
        {
            // Recheck the identity around the SQLite read so a replaced release never inherits stale bytes.
            *cached = Some((stamp, body.clone()));
        }
        (code, body, code == 200)
    }
}
fn serve(db: PathBuf, port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let server = Arc::new(Server::http(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?);
    let _ = platform::LISTEN.set(format!("127.0.0.1:{port}"));
    let db = Arc::new(db);
    let graph = Arc::new(GraphCache::default());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let server = server.clone();
            let db = db.clone();
            let graph = graph.clone();
            scope.spawn(move || {
                for req in server.incoming_requests() {
                    platform::respond(req, &db, &graph);
                }
            });
        }
    });
    Ok(())
}
fn tool(db: &Path, method: &str, params: &Value) -> Result<Value, Value> {
    let result = match method {
        "tools/list" => json!({"tools":ROUTES.iter().map(|route|{
            let properties:serde_json::Map<_,_>=route.keys.iter().map(|k|((*k).to_string(),json!({"type":if ["limit","offset","authority_id"].contains(k){"integer"}else{"string"}}))).collect();
            let description = if matches!(route.name, "competence_resolve" | "authority_resolution") {
                concat!(
                    "Use the place_id from place_resolve. Read resolved for the primary office and filing_offices for intake. ",
                    "Check service_role and service_review.scope_de or service_reviews for each benefit. A casework desk can act for a different provider. ",
                    "Keep related_offices separate from candidates. Never select one of several branches without the missing facts. ",
                    "Keep caveats and critical_warning. Prefer resolved.service_contact for this task and municipality. ",
                    "For candidates, keep each service_contact with its own office. Read visiting_address and other_visiting_addresses before a visit. ",
                    "A shared mailbox does not select a branch. Distinguish postal_address from service_locations. ",
                    "Label body.administration and email_scope=administration as general contacts. A provider or administration alone cannot confirm a branch. ",
                    "For the BA provider's registered name copy resolved.ba_provider.name verbatim when present. ",
                    "ba_district is separate district context and cannot establish the office identity or a filing address."
                ).to_owned()
            } else if route.name == "authority_detail" {
                "Look up a registered office by authority_id and snapshot_id. Use the resolution for service_contact, the role of each office and the municipality covered.".to_owned()
            } else {
                format!("Read Taper {}", route.path)
            };
            json!({"name":route.name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":route.required,"additionalProperties":false}})
        }).collect::<Vec<_>>()}),
        "tools/call" => {
            let Some(route) = ROUTES.iter().find(|r| params["name"] == r.name) else {
                return Err(sntiq_mcp_skills::error(-32602, "Unknown tool"));
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let Some(map) = args.as_object() else {
                return Err(sntiq_mcp_skills::error(
                    -32602,
                    "arguments must be an object",
                ));
            };
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            let mut path = route.path.to_string();
            for (k, v) in map {
                if let Some((base, key)) = route.path_param()
                    && k == key
                {
                    let val = if let Some(v) = v.as_str() {
                        v.to_owned()
                    } else {
                        v.to_string()
                    };
                    path = format!(
                        "{base}{}",
                        percent_encoding::utf8_percent_encode(
                            &val,
                            percent_encoding::NON_ALPHANUMERIC
                        )
                    );
                    continue;
                }
                match v {
                    Value::String(s) => {
                        query.append_pair(k, s);
                    }
                    Value::Number(n) => {
                        query.append_pair(k, &n.to_string());
                    }
                    _ => return Err(sntiq_mcp_skills::error(-32602, "Invalid argument type")),
                }
            }
            let (status, data) = request(db, &path, query_scope(&query.finish()));
            let structured = if data.is_object() {
                data.clone()
            } else {
                json!({"results":data})
            };
            json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":structured,"isError":status>=400})
        }
        _ => return Err(sntiq_mcp_skills::error(-32601, "Method not found")),
    };
    Ok(result)
}
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let opts = Args::parse();
    match opts.command {
        Command::Get { url } => println!("{}", get(&opts.db, &url).1),
        Command::Serve { port } => serve(opts.db, port)?,
        Command::BuildSources {
            snapshots,
            built_at,
        } => {
            let receipt = sntiq_taper::ingest::build(&opts.db, &snapshots, built_at.as_deref())?;
            println!("{receipt}");
        }
        Command::Stdio => {
            let server = sntiq_mcp_skills::Server::new(
                "sntiq-taper",
                env!("CARGO_PKG_VERSION"),
                &["2025-06-18"],
                &[include_str!("../skills/taper-find-authority/SKILL.md")],
            );
            server.stdio(|method, params, _| tool(&opts.db, method, params))?;
        }
    }
    Ok(())
}
