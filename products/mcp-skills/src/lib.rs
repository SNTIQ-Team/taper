//! Immutable single-file Agent Skills on the same stdio connection as product tools.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, Write};

const MODERN: &str = "2026-07-28";
const PROTOCOL: &str = "io.modelcontextprotocol/protocolVersion";

struct Skill {
    uri: String,
    entry: Value,
    resource: Value,
    text: &'static str,
}

impl Skill {
    fn new(text: &'static str) -> Self {
        // The shipped files use two single-line plain YAML scalars. Fail at
        // startup if an edit introduces a new field or a multiline value.
        let (header, _) = text
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .expect("invalid skill frontmatter");
        let (name, description) = header.split_once('\n').expect("missing skill description");
        let name = name
            .strip_prefix("name: ")
            .expect("invalid skill name field");
        let description = description
            .strip_prefix("description: ")
            .expect("invalid skill description field");
        assert!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
        assert!(!description.is_empty() && !description.contains('\n'));
        let uri = format!("skill://sntiq/{name}/SKILL.md");
        let digest = format!("sha256:{:x}", Sha256::digest(text.as_bytes()));
        let entry = json!({"uri":uri,"frontmatter":{"name":name,"description":description},"resources":[{"uri":uri,"size":text.len(),"digest":digest}]});
        let resource = json!({"uri":uri,"name":name,"description":description,"mimeType":"text/markdown","size":text.len()});
        Self {
            uri,
            entry,
            resource,
            text,
        }
    }
}

pub fn error(code: i32, message: &str) -> Value {
    json!({"code":code,"message":message})
}

pub struct Server {
    identity: Value,
    legacy_versions: &'static [&'static str],
    skills: Vec<Skill>,
}

impl Server {
    pub fn new(
        name: &str,
        version: &str,
        legacy_versions: &'static [&'static str],
        texts: &[&'static str],
    ) -> Self {
        assert!(!legacy_versions.is_empty());
        let mut skills: Vec<Skill> = texts.iter().map(|text| Skill::new(text)).collect();
        skills.sort_by(|a, b| a.uri.cmp(&b.uri));
        assert!(skills.windows(2).all(|pair| pair[0].uri != pair[1].uri));
        Self {
            identity: json!({"name":name,"version":version}),
            legacy_versions,
            skills,
        }
    }

    fn capabilities(&self) -> Value {
        json!({"tools":{"listChanged":false},"resources":{},"extensions":{"io.modelcontextprotocol/skills":{}}})
    }

    fn result(
        &self,
        request: &Value,
        wire: &str,
        legacy: &mut bool,
        tools: &mut impl FnMut(&str, &Value, &str) -> Result<Value, Value>,
    ) -> Result<Value, Value> {
        let method = request["method"].as_str().expect("validated method");
        let params = &request["params"];
        if method == "initialize" {
            let offered = params["protocolVersion"].as_str().unwrap_or("");
            let version = self
                .legacy_versions
                .iter()
                .copied()
                .find(|v| *v == offered)
                .unwrap_or(self.legacy_versions[0]);
            *legacy = true;
            return Ok(
                json!({"protocolVersion":version,"capabilities":self.capabilities(),"serverInfo":self.identity}),
            );
        }

        let meta = &params["_meta"];
        // The original product CLIs also accept unversioned, direct tool calls.
        // Keep that surface. Modern resource operations always carry metadata.
        let modern = meta.get(PROTOCOL).is_some()
            || method == "server/discover"
            || (!*legacy && (method.starts_with("skills/") || method.starts_with("resources/")));
        if modern {
            let version = meta[PROTOCOL]
                .as_str()
                .ok_or_else(|| error(-32602, "Missing protocol version"))?;
            if version != MODERN {
                return Err(
                    json!({"code":-32022,"message":"Unsupported protocol version","data":{"requested":version,"supported":self.versions()}}),
                );
            }
            let client = &meta["io.modelcontextprotocol/clientInfo"];
            if !client["name"].is_string()
                || !client["version"].is_string()
                || !meta["io.modelcontextprotocol/clientCapabilities"].is_object()
            {
                return Err(error(-32602, "Missing client identity or capabilities"));
            }
        }
        if matches!(
            method,
            "tools/list" | "resources/list" | "resources/templates/list" | "skills/list"
        ) && params.get("cursor").is_some()
        {
            return Err(error(-32602, "Unknown cursor"));
        }
        let mut result = match method {
            "server/discover" => {
                json!({"supportedVersions":self.versions(),"capabilities":self.capabilities()})
            }
            "ping" => json!({}),
            "resources/templates/list" => json!({"resourceTemplates":[]}),
            "resources/list" => {
                json!({"resources":self.skills.iter().map(|s| &s.resource).collect::<Vec<_>>()})
            }
            "skills/list" => {
                json!({"skills":self.skills.iter().map(|s| &s.entry).collect::<Vec<_>>()})
            }
            "skills/get" | "resources/read" => {
                let uri = params["uri"]
                    .as_str()
                    .ok_or_else(|| error(-32602, "Expected a skill URI"))?;
                let skill = self
                    .skills
                    .iter()
                    .find(|s| s.uri == uri)
                    .ok_or_else(|| error(-32602, "Unknown skill URI"))?;
                if method == "skills/get" {
                    json!({"skill":skill.entry})
                } else {
                    json!({"contents":[{"uri":uri,"mimeType":"text/markdown","text":skill.text}]})
                }
            }
            "tools/list" | "tools/call" => tools(method, params, wire)?,
            _ => return Err(error(-32601, "Method not found")),
        };
        if modern {
            result["resultType"] = json!("complete");
            if !matches!(method, "tools/call" | "ping") {
                result["ttlMs"] = json!(0);
                result["cacheScope"] = json!("private");
            }
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":self.identity});
        }
        Ok(result)
    }

    fn versions(&self) -> Vec<&str> {
        std::iter::once(MODERN)
            .chain(self.legacy_versions.iter().copied())
            .collect()
    }

    pub fn stdio(
        &self,
        mut tools: impl FnMut(&str, &Value, &str) -> Result<Value, Value>,
    ) -> io::Result<()> {
        let mut output = io::stdout().lock();
        let mut legacy = false;
        for line in io::stdin().lock().lines() {
            let wire = line?;
            if wire.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&wire) {
                Err(_) => json!({"jsonrpc":"2.0","id":null,"error":error(-32700,"Parse error")}),
                Ok(req)
                    if req["jsonrpc"] != "2.0"
                        || !req["method"].is_string()
                        || req
                            .get("id")
                            .is_some_and(|v| !v.is_string() && !v.is_u64() && !v.is_i64()) =>
                {
                    json!({"jsonrpc":"2.0","id":null,"error":error(-32600,"Invalid request")})
                }
                Ok(req) => {
                    let Some(id) = req.get("id") else {
                        continue;
                    };
                    match self.result(&req, &wire, &mut legacy, &mut tools) {
                        Ok(val) => json!({"jsonrpc":"2.0","id":id,"result":val}),
                        Err(err) => json!({"jsonrpc":"2.0","id":id,"error":err}),
                    }
                }
            };
            serde_json::to_writer(&mut output, &reply)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYBOOK: &str = "---\nname: check-source\ndescription: Read a quoted passage.\n---\n\n# Read the source\n\nFind the printed numéro.\n";

    fn catalog() -> Server {
        Server::new("reader", "1", &["2025-11-25"], &[PLAYBOOK])
    }

    fn meta() -> Value {
        json!({"io.modelcontextprotocol/protocolVersion":MODERN,
            "io.modelcontextprotocol/clientInfo":{"name":"review","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}})
    }

    fn request(
        s: &Server,
        method: &str,
        parameters: Value,
        legacy: &mut bool,
    ) -> Result<Value, Value> {
        let msg = json!({"method":method,"params":parameters});
        s.result(&msg, "", legacy, &mut |_, _, _| {
            panic!("skill discovery called product tools")
        })
    }

    #[test]
    fn modern_metadata_and_digest_do_not_require_a_handshake() {
        let s = catalog();
        let mut legacy = false;
        let list = request(&s, "skills/list", json!({"_meta":meta()}), &mut legacy).unwrap();
        let entry = &list["skills"][0];
        assert_eq!(list["resultType"], "complete");
        assert_eq!(entry["frontmatter"]["name"], "check-source");
        assert!(!list.to_string().contains("Find the printed"));
        let uri = &entry["uri"];
        let fetched = request(
            &s,
            "skills/get",
            json!({"_meta":meta(),"uri":uri}),
            &mut legacy,
        )
        .unwrap();
        assert_eq!(fetched["skill"], *entry);
        let read = request(
            &s,
            "resources/read",
            json!({"_meta":meta(),"uri":uri}),
            &mut legacy,
        )
        .unwrap();
        let body = read["contents"][0]["text"].as_str().unwrap();
        assert_eq!(body, PLAYBOOK);
        assert_eq!(entry["resources"][0]["size"], body.len());
        assert_eq!(
            entry["resources"][0]["digest"],
            format!("sha256:{:x}", Sha256::digest(body.as_bytes()))
        );
    }

    #[test]
    fn mixed_protocol_requests_keep_independent_metadata_and_closed_resource_uris() {
        let s = catalog();
        let mut legacy = false;
        assert_eq!(
            request(&s, "skills/list", json!({}), &mut legacy).unwrap_err()["code"],
            -32602
        );
        let init=request(&s,"initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"v","version":"1"}}),&mut legacy).unwrap();
        assert_eq!(init["protocolVersion"], "2025-11-25");
        let list = request(&s, "skills/list", json!({}), &mut legacy).unwrap();
        assert!(list.get("resultType").is_none());
        let mut unsupported = meta();
        unsupported[PROTOCOL] = json!("1900-01-01");
        let err = request(
            &s,
            "resources/list",
            json!({"_meta":unsupported}),
            &mut legacy,
        )
        .unwrap_err();
        assert_eq!(err["code"], -32022);
        assert_eq!(err["data"]["supported"], json!([MODERN, "2025-11-25"]));
        for uri in ["file:///a", "skill://sntiq/check-source/../other/SKILL.md"] {
            assert_eq!(
                request(&s, "resources/read", json!({"uri":uri}), &mut legacy).unwrap_err()["code"],
                -32602
            );
        }
        assert_eq!(
            request(&s, "skills/list", json!({"cursor":"unknown"}), &mut legacy).unwrap_err()["code"],
            -32602
        );
    }
}
