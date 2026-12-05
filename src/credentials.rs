use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub type Credentials = BTreeMap<String, CredentialRef>;
pub type Tokens = BTreeMap<String, String>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum CredentialRef {
    Database {
        id: Uuid,
    },
    #[serde(alias = "env", alias = "keychain")]
    Legacy,
}

#[derive(Default)]
pub struct Binding {
    pub refs: Credentials,
    pub tokens: Tokens,
    new: Vec<(Uuid, String)>,
}

impl Binding {
    pub fn prepare(
        db: &Connection,
        previous: &Credentials,
        mut input: Tokens,
        required: &[String],
    ) -> Result<Self> {
        ensure!(
            input.keys().all(|alias| required.contains(alias)),
            "存在工作流未声明的 Token"
        );
        let mut binding = Self::default();
        for alias in required {
            let stored = lookup(db, previous, alias)?;
            let value = input.remove(alias).map(|value| value.trim().to_owned());
            let (reference, token) = match (value, stored) {
                (Some(value), Some((id, token))) if value == token => {
                    (CredentialRef::Database { id }, token)
                }
                (Some(value), _) => {
                    ensure!(
                        !value.is_empty() && value.len() <= 32_768,
                        "Token {alias} 为空或过长"
                    );
                    let id = Uuid::new_v4();
                    binding.new.push((id, value.clone()));
                    (CredentialRef::Database { id }, value)
                }
                (None, Some((id, token))) => (CredentialRef::Database { id }, token),
                (None, None) => anyhow::bail!("请填写 Token（{alias}）"),
            };
            binding.refs.insert(alias.clone(), reference);
            binding.tokens.insert(alias.clone(), token);
        }
        Ok(binding)
    }

    pub fn persist(&self, db: &Connection) -> Result<()> {
        for (id, token) in &self.new {
            db.execute(
                "INSERT INTO tokens (id, value) VALUES (?1, ?2)",
                params![id.to_string(), token],
            )?;
        }
        Ok(())
    }
}

fn lookup(db: &Connection, items: &Credentials, alias: &str) -> Result<Option<(Uuid, String)>> {
    let Some(CredentialRef::Database { id }) = items.get(alias) else {
        return Ok(None);
    };
    let stored = db
        .query_row(
            "SELECT value FROM tokens WHERE id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.map(|token| (*id, token)))
}

pub fn load(db: &Connection, items: &Credentials, required: &[String]) -> Result<Tokens> {
    required
        .iter()
        .map(|alias| {
            let (_, value) =
                lookup(db, items, alias)?.with_context(|| format!("请填写 Token（{alias}）"))?;
            Ok((alias.clone(), value))
        })
        .collect()
}

pub fn remove_unretained(
    db: &Connection,
    previous: &Credentials,
    retained: &Credentials,
) -> Result<()> {
    for reference in previous.values() {
        if let CredentialRef::Database { id } = reference
            && !retained.values().any(|keep| keep == reference)
        {
            db.execute("DELETE FROM tokens WHERE id = ?1", [id.to_string()])?;
        }
    }
    Ok(())
}

pub fn remove_draft_tokens(db: &Connection, refs: &Credentials) -> Result<()> {
    for reference in refs.values() {
        if let CredentialRef::Database { id } = reference {
            db.execute(
                "DELETE FROM tokens WHERE id = ?1 AND NOT EXISTS (
                    SELECT 1 FROM versions, json_each(versions.doc, '$.credentials') AS credential
                    WHERE json_extract(credential.value, '$.id') = ?1
                )",
                [id.to_string()],
            )?;
        }
    }
    Ok(())
}

pub fn value<'a>(tokens: &'a Tokens, alias: &str) -> Result<&'a str> {
    tokens
        .get(alias)
        .map(String::as_str)
        .with_context(|| format!("缺少 Token（{alias}）"))
}
