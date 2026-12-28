use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

use super::{Coupled, Developer, PairRevisions, Strength};
use crate::repo::Coupling;

pub(super) fn degree(shared: i64, revs_a: i64, revs_b: i64) -> i64 {
    if revs_a + revs_b == 0 {
        0
    } else {
        shared * 200 / (revs_a + revs_b)
    }
}

pub(super) fn strength_of(p: &PairRevisions, c: &Coupling) -> Option<Strength> {
    let d = degree(p.shared, p.revs_a, p.revs_b);
    (p.revs_a + p.revs_b >= 2 * i64::from(c.min_revs)
        && p.shared >= i64::from(c.min_shared_revs)
        && d >= i64::from(c.min_coupling)
        && d <= i64::from(c.max_coupling))
    .then(|| Strength {
        degree: d,
        shared_revisions: p.shared,
        average_revisions: (p.revs_a + p.revs_b + 1) / 2,
    })
}

pub(super) fn strongest_first(a: &Strength, b: &Strength) -> std::cmp::Ordering {
    b.degree
        .cmp(&a.degree)
        .then(b.shared_revisions.cmp(&a.shared_revisions))
}

pub(super) fn coupled(conn: &Connection, path: &str, c: &Coupling) -> Result<Vec<Coupled>> {
    let mut stmt = conn.prepare(
        "SELECT other, shared, ra.small_revs, rb.small_revs FROM (
             SELECT b AS other, shared FROM pair_revs WHERE a = ?1
             UNION ALL SELECT a AS other, shared FROM pair_revs WHERE b = ?1
         )
         JOIN files f ON f.path = other
         JOIN file_revs ra ON ra.path = ?1
         JOIN file_revs rb ON rb.path = other",
    )?;
    let mut rows = stmt.query([path])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let other: String = r.get(0)?;
        let revisions = PairRevisions {
            shared: r.get(1)?,
            revs_a: r.get(2)?,
            revs_b: r.get(3)?,
        };
        if let Some(strength) = Strength::of(&revisions, c) {
            out.push(Coupled {
                path: other,
                strength,
            });
        }
    }
    out.sort_by(|a, b| {
        a.strength
            .strongest_first(&b.strength)
            .then(a.path.cmp(&b.path))
    });
    Ok(out)
}

pub(super) fn main_developer(conn: &Connection, path: &str) -> Result<Option<Developer>> {
    let total: Option<i64> = conn
        .query_row("SELECT revs FROM file_revs WHERE path = ?1", [path], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(total) = total.filter(|t| *t > 0) else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT author, revs FROM author_revs WHERE path = ?1 ORDER BY revs DESC, author LIMIT 1",
            [path],
            |r| {
                let revisions: i64 = r.get(1)?;
                Ok(Developer {
                    name: r.get(0)?,
                    revisions,
                    total_revisions: total,
                    ownership: revisions * 100 / total,
                })
            },
        )
        .optional()?)
}

pub(super) fn revisions(conn: &Connection, path: &str) -> Result<i64> {
    Ok(conn
        .query_row("SELECT revs FROM file_revs WHERE path = ?1", [path], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::super::{
        Authorship, Counts, FileRevs, Pair, degree, main_developer, migrate_sqlite_renames,
        revisions,
    };
    use crate::store::Store;

    #[test]
    fn degree_matches_code_maat() -> Result<()> {
        if degree(5, 6, 8) != 71 || degree(4, 4, 4) != 100 || degree(0, 0, 0) != 0 {
            bail!("degree mismatch");
        }
        Ok(())
    }

    #[test]
    fn counts_apply_renames_handles_swaps_and_chains_atomically() -> Result<()> {
        let mut counts = Counts::default();
        counts.revs.insert(
            "a.rs".to_string(),
            FileRevs {
                revs: 3,
                small_revs: 3,
            },
        );
        counts.revs.insert(
            "b.rs".to_string(),
            FileRevs {
                revs: 7,
                small_revs: 5,
            },
        );
        counts.add_author("a.rs".to_string(), "Ada".to_string(), 3);
        counts.add_author("b.rs".to_string(), "Grace".to_string(), 7);
        counts.add_pair("a.rs".to_string(), "c.rs".to_string(), 2);
        counts.add_pair("b.rs".to_string(), "c.rs".to_string(), 4);
        counts.apply_renames(&[
            ("b.rs".to_string(), "a.rs".to_string()),
            ("a.rs".to_string(), "z.rs".to_string()),
        ]);
        let path_a = "a.rs";
        let path_b = "b.rs";
        let path_z = "z.rs";
        if counts.revs.get(path_a).map(|r| r.revs) != Some(7)
            || counts.revs.get(path_z).map(|r| r.revs) != Some(3)
            || counts.revs.contains_key(path_b)
        {
            bail!("chain rename corrupted file_revs");
        }
        if counts.authors.get(&Authorship {
            path: "a.rs".to_string(),
            author: "Grace".to_string(),
        }) != Some(&7)
            || counts.authors.get(&Authorship {
                path: "z.rs".to_string(),
                author: "Ada".to_string(),
            }) != Some(&3)
        {
            bail!("chain rename corrupted author_revs");
        }
        counts.apply_renames(&[
            ("a.rs".to_string(), "z.rs".to_string()),
            ("z.rs".to_string(), "a.rs".to_string()),
        ]);
        if counts.revs.get(path_z).map(|r| r.revs) != Some(7)
            || counts.revs.get(path_a).map(|r| r.revs) != Some(3)
        {
            bail!("swap rename corrupted file_revs");
        }
        let ac = Pair::ordered("a.rs".to_string(), "c.rs".to_string());
        let zc = Pair::ordered("z.rs".to_string(), "c.rs".to_string());
        if ac.and_then(|p| counts.pairs.get(&p).copied()) != Some(2)
            || zc.and_then(|p| counts.pairs.get(&p).copied()) != Some(4)
        {
            bail!("swap rename corrupted pair_revs");
        }
        Ok(())
    }

    #[test]
    fn migrate_sqlite_renames_handles_swaps_and_chains() -> Result<()> {
        let dir = tempfile::TempDir::new()?;
        let mut store = Store::open(&dir.path().join("index.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO file_revs(path, revs, small_revs) VALUES ('a.rs', 2, 2), ('b.rs', 5, 5)",
                [],
            )?;
            tx.execute(
                "INSERT INTO author_revs(path, author, revs) VALUES ('a.rs', 'Ada', 2), ('b.rs', 'Grace', 5)",
                [],
            )?;
            tx.execute(
                "INSERT INTO pair_revs(a, b, shared) VALUES ('a.rs', 'c.rs', 1), ('b.rs', 'c.rs', 4)",
                [],
            )?;
            migrate_sqlite_renames(
                tx,
                &[
                    ("b.rs".to_string(), "a.rs".to_string()),
                    ("a.rs".to_string(), "z.rs".to_string()),
                ],
            )?;
            migrate_sqlite_renames(
                tx,
                &[
                    ("a.rs".to_string(), "z.rs".to_string()),
                    ("z.rs".to_string(), "a.rs".to_string()),
                ],
            )?;
            Ok(())
        })?;
        if revisions(store.conn(), "a.rs")? != 2
            || revisions(store.conn(), "z.rs")? != 5
            || revisions(store.conn(), "b.rs")? != 0
        {
            bail!("sqlite rename migration corrupted file_revs");
        }
        let a_dev = main_developer(store.conn(), "a.rs")?;
        let z_dev = main_developer(store.conn(), "z.rs")?;
        if a_dev.as_ref().map(|d| d.name.as_str()) != Some("Ada")
            || z_dev.as_ref().map(|d| d.name.as_str()) != Some("Grace")
        {
            bail!("sqlite rename migration corrupted author_revs: {a_dev:?} {z_dev:?}");
        }
        let ac_shared: i64 = store.conn().query_row(
            "SELECT shared FROM pair_revs WHERE a = 'a.rs' AND b = 'c.rs'",
            [],
            |r| r.get(0),
        )?;
        let zc_shared: i64 = store.conn().query_row(
            "SELECT shared FROM pair_revs WHERE a = 'c.rs' AND b = 'z.rs'",
            [],
            |r| r.get(0),
        )?;
        if ac_shared != 1 || zc_shared != 4 {
            bail!("sqlite rename migration corrupted pair_revs: ac={ac_shared} zc={zc_shared}");
        }
        Ok(())
    }
}
