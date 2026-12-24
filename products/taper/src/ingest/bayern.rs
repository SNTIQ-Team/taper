use super::{
    pvog::{AssignmentSource, add_assignment},
    *,
};
use crate::store::normalize;
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};
const URL: &str = "https://www.bayernportal.de/dokumente/behoerde/";
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+?)\s+(\d{5})\s+(.+)").unwrap());
static ROOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(Landratsamt|Stadt|Landeshauptstadt)\s+").unwrap());
static KINDS: LazyLock<Vec<(&str, Regex, bool)>> = LazyLock::new(|| {
    REF["departments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            let input = string(&pair[0]);
            let special = input.contains("grundsicherung(?!.*arbeit)");
            let rule = input.replace("|grundsicherung(?!.*arbeit)", "");
            (
                string(&pair[1]),
                Regex::new(&format!("(?i){rule}")).unwrap(),
                special,
            )
        })
        .collect()
});
static EXCLUDED: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    REF["department_exclusions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| {
            (
                string(&pair[0]),
                Regex::new(&format!("(?i){}", string(&pair[1]))).unwrap(),
            )
        })
        .collect()
});
static STRONG: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    REF["department_replace_requires"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| {
            (
                string(&pair[0]),
                Regex::new(&format!("(?i){}", string(&pair[1]))).unwrap(),
            )
        })
        .collect()
});
fn replaces(kind: &str, name: &str) -> bool {
    STRONG
        .iter()
        .filter(|(k, _)| *k == kind)
        .all(|(_, r)| r.is_match(name))
}
fn categories(name: &str) -> Vec<&'static str> {
    let n = name.to_lowercase();
    KINDS
        .iter()
        .filter(|(k, _, _)| !EXCLUDED.iter().any(|(x, r)| x == k && r.is_match(name)))
        .filter(|(_, r, extra)| {
            r.is_match(name)
                || (*extra
                    && n.lines().any(|line| {
                        line.rsplit_once("grundsicherung")
                            .is_some_and(|(_, after)| !after.contains("arbeit"))
                    }))
        })
        .map(|(k, _, _)| *k)
        .collect()
}
fn find_district<'a>(root: &str, districts: &'a [(String, String, String)]) -> Option<&'a str> {
    let city = root.starts_with("Stadt ")
        || root.starts_with("Landeshauptstadt")
        || root.contains("Kreisfreie Stadt");
    let name = normalize(&ROOT.replace(&root.replace(", Kreisfreie Stadt", ""), ""));
    let mut matching = districts.iter().filter(|(n, _, _)| *n == name);
    matching
        .clone()
        .find(|(_, ty, _)| ty.contains("tadt") == city)
        .or_else(|| matching.next())
        .map(|(_, _, d)| d.as_str())
}
pub(super) fn load(db: &Connection, path: &Path, stamp: &str) -> Result<()> {
    let date = day(path)?;
    let mut stmt = db.prepare("SELECT ags,name,kind FROM kreis WHERE land_code='09'")?;
    let districts: Vec<(String, String, String)> = stmt
        .query_map([], |r| {
            Ok((normalize(&r.get::<_, String>(1)?), r.get(2)?, r.get(0)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut groups: IndexMap<String, Vec<Value>> = IndexMap::new();
    stream(&path.join("units.jsonl"), |v| {
        groups.entry(s(&v, "root_id").into()).or_default().push(v);
        Ok(())
    })?;
    for (id, units) in &groups {
        let root = s(&units[0], "root_name");
        let clean = root.replace(", Kreisfreie Stadt", "");
        let norm = normalize(&clean);
        let district = find_district(root, &districts);
        let root_id: Option<i64> = db
            .prepare_cached("SELECT id FROM authority WHERE name_norm=? AND valid_to IS NULL")?
            .query_row([&norm], |r| r.get(0))
            .optional()?;
        let root_id = if let Some(r) = root_id {
            r
        } else {
            db.prepare_cached("INSERT INTO authority(kind,name,name_norm,source,source_url,fetched_at) VALUES ('sonstige',?,?,'bayernportal',?,?)")?.execute(params![clean,norm,format!("{URL}{id}"),date])?;
            db.last_insert_rowid()
        };
        let mut parent = HashMap::new();
        let mut kinds = HashMap::new();
        for unit in units {
            parent.insert(s(unit, "key"), s(unit, "parent_key"));
            kinds.insert(s(unit, "key"), categories(s(unit, "name")));
        }
        let mut shadowed: HashMap<&str, HashSet<&str>> = HashMap::new();
        for unit in units {
            let key = s(unit, "key");
            let mut next = parent.get(key).copied().unwrap_or("");
            let mut visited = HashSet::new();
            while !next.is_empty() {
                if !visited.insert(next) {
                    bail!("cycle in the department hierarchy")
                }
                if let Some(other) = kinds.get(next) {
                    for &k in &kinds[key] {
                        if other.contains(&k) {
                            shadowed.entry(next).or_default().insert(k);
                        }
                    }
                }
                next = parent.get(next).copied().unwrap_or("");
            }
        }
        let mut unit_ids = HashMap::new();
        let mut hits: IndexMap<&str, Vec<(i64, &str)>> = IndexMap::new();
        for unit in units {
            let key = s(unit, "key");
            let name = s(unit, "name");
            let lower = name.to_lowercase();
            let fullname = if ["landratsamt", "stadt", "landeshauptstadt"]
                .iter()
                .any(|p| lower.starts_with(p))
            {
                name.to_string()
            } else {
                format!("{root} - {name}")
            };
            let allowed: Vec<_> = kinds[key]
                .iter()
                .copied()
                .filter(|k| !shadowed.get(key).is_some_and(|v| v.contains(k)))
                .collect();
            let oe = s(unit, "oe_id");
            let url = if oe.is_empty() {
                format!("{URL}{id}/organigramm")
            } else {
                format!("{URL}{oe}")
            };
            let args = [
                json!(allowed.first().unwrap_or(&"sonstige")),
                json!(fullname),
                json!(normalize(&fullname)),
                unit["postal_address"].clone(),
                unit["phone"].clone(),
                unit["fax"].clone(),
                unit["email"].clone(),
                json!(url),
                json!(date),
            ];
            exec(
                db,
                "INSERT INTO authority(kind,name,name_norm,postal_address,phone,fax,email,source,source_url,fetched_at) VALUES (?,?,?,?,?,?,?,'bayernportal',?,?)",
                &args,
            )?;
            let aid = db.last_insert_rowid();
            unit_ids.insert(key, aid);
            if let Some(c) = ADDRESS.captures(s(unit, "address")) {
                db.prepare_cached("UPDATE authority SET street=?,plz=?,city=? WHERE id=?")?
                    .execute(params![&c[1], &c[2], &c[3], aid])?;
            }
            if !oe.is_empty() {
                db.prepare_cached(
                    "INSERT OR IGNORE INTO authority_external_id VALUES (?,'bayernportal_oe',?)",
                )?
                .execute(params![aid, oe])?;
            }
            if let Some(d) = district {
                for kind in allowed {
                    add_assignment(
                        db,
                        aid,
                        kind,
                        "kreis",
                        d,
                        0,
                        AssignmentSource {
                            name: "bayernportal",
                            date,
                            reference: &format!("unit:{key}"),
                            url: &url,
                            derivation: Some("bayernportal_department_name_classification"),
                        },
                    )?;
                    hits.entry(kind).or_default().push((aid, name));
                }
            }
        }
        for unit in units {
            let child = unit_ids.get(s(unit, "key"));
            let par = s(unit, "parent_key");
            let p = if par.is_empty() {
                Some(&root_id)
            } else {
                unit_ids.get(par)
            };
            if let (Some(a), Some(b)) = (child, p)
                && a != b
            {
                db.prepare_cached("INSERT OR IGNORE INTO authority_edge(from_authority,to_authority,relation,matter,note,delta,trust,source,source_url) VALUES (?,?,'parent',NULL,'bayernportal organigramm',0.45,0.90,'bayernportal',?)")?.execute(params![a,b,format!("{URL}{id}/organigramm")])?;
            }
        }
        if let Some(d) = district {
            for (kind, ids) in hits {
                // a department replaces the register's office only when its name is strong
                // evidence for the kind (sozialamt: an SGB XII office, not any "sozial" unit)
                if let [(id, name)] = ids[..]
                    && replaces(kind, name)
                {
                    db.prepare_cached("DELETE FROM competence WHERE kind=? AND rank=0 AND authority_id!=? AND authority_id IN (SELECT id FROM authority WHERE source='pvog') AND ((level='kreis' AND area=?) OR (level='gemeinde' AND substr(area,1,5)=?))")?.execute(params![kind,id,d,d])?;
                }
            }
        }
    }
    let pairs=db.prepare("SELECT p.id,MIN(b.id) FROM authority p JOIN authority b ON b.name_norm=p.name_norm AND b.source='bayernportal' AND b.valid_to IS NULL WHERE p.source='pvog' AND p.valid_to IS NULL GROUP BY p.id")?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (old, new) in pairs {
        db.prepare_cached("UPDATE OR IGNORE competence SET authority_id=?,derivation=COALESCE(derivation||';','')||'office_identity_merged_by_name' WHERE authority_id=?")?.execute([new,old])?;
        db.prepare_cached("DELETE FROM competence WHERE authority_id=?")?
            .execute([old])?;
        for col in [
            "street", "plz", "city", "phone", "fax", "email", "web", "hours",
        ] {
            db.prepare_cached(&format!("UPDATE authority SET {col}=COALESCE({col},(SELECT {col} FROM authority WHERE id=?)) WHERE id=?"))?.execute([old,new])?;
        }
        for col in ["from_authority", "to_authority"] {
            db.prepare_cached(&format!(
                "UPDATE OR IGNORE authority_edge SET {col}=? WHERE {col}=?"
            ))?
            .execute([new, old])?;
        }
        db.prepare_cached("DELETE FROM authority_edge WHERE from_authority=? OR to_authority=?")?
            .execute([old, old])?;
        db.prepare_cached("INSERT OR IGNORE INTO authority_external_id SELECT ?,scheme,value FROM authority_external_id WHERE authority_id=?")?.execute([new,old])?;
        db.prepare_cached("UPDATE authority SET valid_to=? WHERE id=?")?
            .execute(params![stamp, old])?;
    }
    db.execute("UPDATE authority SET valid_to=? WHERE source='pvog' AND valid_to IS NULL AND NOT EXISTS(SELECT 1 FROM competence c WHERE c.authority_id=authority.id) AND NOT EXISTS(SELECT 1 FROM court_chain cc WHERE cc.authority_id=authority.id)",[stamp])?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::categories;

    #[test]
    fn a_mediation_unit_must_not_shadow_the_jobcenter() {
        let unit = "Neutrale Schlichtungsstelle für Kooperationspläne im Hause des Erlanger Jobcenters";
        assert!(!categories(unit).contains(&"jobcenter"));
        assert!(categories("Erlanger Jobcenter").contains(&"jobcenter"));
    }

    /// BayernPortal department names: "sozial" alone does not make a unit the Sozialamt
    /// (SGB XII office). Housing, youth-welfare social services and the urban-development
    /// programme "Soziale Stadt" are other offices; the generic match let such a subunit
    /// shadow the real Amt für Soziales above it (Ingolstadt: "Soziales Wohnungswesen").
    #[test]
    fn sozialamt_is_not_claimed_by_housing_youth_or_urban_units() {
        for name in [
            "Soziales Wohnungswesen (Wohnungsamt)",
            "504 - Soziale Stadt Rosenheim",
            "Jugendamt - Sozial 1",
            "Sachgebiet 21-4 Besondere Soziale Dienste",
            "Sachgebiet 52 - Soziale Dienste -",
            "Wohnberechtigung und Vergabe öffentlich geförderter Wohnungen",
        ] {
            assert!(!categories(name).contains(&"sozialamt"), "{name}");
        }
        for name in [
            "Amt für Soziales",
            "Sozialamt",
            "Sachgebiet 21-1 Wirtschaftliche Hilfen",
            "Sachgebiet 24 - Soziales - Wohngeld",
            "Grundsicherung im Alter und bei Erwerbsminderung",
            "Soziale Angelegenheiten",
        ] {
            assert!(categories(name).contains(&"sozialamt"), "{name}");
        }
        assert!(categories("Sachgebiet 24 - Soziales - Wohngeld").contains(&"wohngeldstelle"));
    }

    /// A Staatsangehörigkeit/Einbürgerung unit is the naturalisation office, not the Ausländerbehörde.
    #[test]
    fn naturalisation_units_are_not_the_auslaenderbehoerde() {
        for name in ["Staatsangehörigkeitsrecht, Einbürgerung", "Team Staatsangehörigkeit/Einbürgerung/Namensänderungen", "Aus- und Einreise, Staatsangehörigkeit und Einbürgerung", "Der Allgemeine Sozialdienst für unbegleitete minderjährige Ausländer (UMA)"] {
            assert!(!categories(name).contains(&"auslaenderbehoerde"), "{name}");
        }
        for name in ["Ausländer- und Staatsangehörigkeitsrecht, Einbürgerungen", "Ausländerangelegenheiten und Einbürgerungen", "Ausländerwesen"] {
            assert!(categories(name).contains(&"auslaenderbehoerde"), "{name}");
        }
    }

    /// Only a department whose name names the SGB XII office replaces the register's office.
    #[test]
    fn only_strong_department_names_replace_the_register_sozialamt() {
        use super::replaces;
        for name in ["Amt für Soziales", "Sozialhilfe und Grundsicherung", "Sachgebiet 53 - Soziale Sicherung", "Leistungen SGB XII, AsylbLG", "Sozialamt"] {
            assert!(replaces("sozialamt", name), "{name}");
        }
        for name in ["Abteilung 2 Soziales", "Besondere soziale Angelegenheiten für Erwachsene und Senioren", "P2 Soziales, Bildung, Kultur"] {
            assert!(!replaces("sozialamt", name), "{name}");
        }
        assert!(replaces("jugendamt", "Kreisjugendamt"));
    }
}
