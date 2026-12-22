//! The patch record (contract §2.1): what a person asked for and the diff
//! that does it, stored as a blob that a patched version's `origin` names.

use ciborium::Value;

use crate::cbor;
use crate::digest::Digest;
use crate::fault::{Code, Fault};
use crate::manifest::{MAX_MANIFEST, bad, fields, read_digest, uint};

/// The patch record format this crate reads.
pub const PATCH_FORMAT: u64 = 1;

/// The largest patch record: the same bound as a manifest's.
pub const MAX_PATCH_RECORD: usize = MAX_MANIFEST;

/// A patch record, as checked. Unknown keys are ignored, as a reader of a
/// manifest ignores them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchRecord {
    /// What the person asked for, as whoever made the patch says: one item
    /// for each thing, in order. Cumulative, as the diff is.
    pub intent: Vec<String>,
    /// The manifest digest of the version it changes.
    pub base: Digest,
    /// The blob holding a unified diff from the base's source to the new one.
    pub diff: Digest,
    /// Whether the recipe's acceptance test passed on the new tree.
    pub passed: bool,
    /// The blob holding the test's output, if kept.
    pub log: Option<Digest>,
    /// What wrote the diff, for people.
    pub agent: Option<String>,
    /// When the patch was made, in milliseconds since the Unix epoch.
    pub created: Option<u64>,
}

impl PatchRecord {
    /// Reads a patch record from its bytes: CBOR inside the manifest's
    /// subset and in its canonical form, at most [`MAX_PATCH_RECORD`] bytes. Every fault is
    /// `bad_manifest`, since a record is checked when the manifest that names
    /// it is published, except an unknown digest algorithm, which stays
    /// `unsupported_alg`.
    pub fn decode(bytes: &[u8]) -> Result<PatchRecord, Fault> {
        if bytes.len() > MAX_PATCH_RECORD {
            return Err(bad(format!(
                "patch record is {} bytes, over {MAX_PATCH_RECORD}",
                bytes.len()
            )));
        }
        let value = cbor::decode(bytes).map_err(|e| bad(format!("patch record has {e}")))?;
        // A record is stored as it was written, so the same record in
        // another encoding would be another blob.
        if cbor::encode(&value).map_err(|e| bad(format!("patch record has {e}")))? != bytes {
            return Err(bad("patch record is not in the canonical form"));
        }
        PatchRecord::from_value(&value)
    }

    fn from_value(value: &Value) -> Result<PatchRecord, Fault> {
        let r = fields(value, "patch record")?;
        let format = r
            .get("format")
            .ok_or_else(|| bad("patch record has no format"))?;
        let format = uint(format, "patch record format")?;
        if format != PATCH_FORMAT {
            return Err(bad(format!(
                "patch record format {format} is not {PATCH_FORMAT}"
            )));
        }
        let intent = match r.get("intent") {
            Some(Value::Array(items)) if !items.is_empty() => items
                .iter()
                .map(|i| match i {
                    Value::Text(s) => Ok(s.clone()),
                    _ => Err(bad("patch record intent holds something not text")),
                })
                .collect::<Result<Vec<_>, Fault>>()?,
            Some(Value::Array(_)) => return Err(bad("patch record intent is empty")),
            Some(_) => return Err(bad("patch record intent is not an array")),
            None => return Err(bad("patch record has no intent")),
        };
        let digest = |key: &str| {
            let d = r
                .get(key)
                .ok_or_else(|| bad(format!("patch record has no {key}")))?;
            read_digest(d, &format!("patch.{key}"))
        };
        let base = digest("base")?;
        let diff = digest("diff")?;
        let test = fields(
            r.get("test")
                .ok_or_else(|| bad("patch record has no test"))?,
            "patch record test",
        )?;
        let passed = match test.get("passed") {
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(bad("patch record test.passed is not a bool")),
            None => return Err(bad("patch record test has no passed")),
        };
        let log = test
            .get("log")
            .map(|d| read_digest(d, "patch.test.log"))
            .transpose()?;
        let agent = match r.get("agent") {
            None => None,
            Some(Value::Text(s)) => Some(s.clone()),
            Some(_) => return Err(bad("patch record agent is not text")),
        };
        let created = r
            .get("created")
            .map(|v| uint(v, "patch record created"))
            .transpose()?;
        Ok(PatchRecord {
            intent,
            base,
            diff,
            passed,
            log,
            agent,
            created,
        })
    }

    /// The record as a value with only its own keys, in no particular order;
    /// its canonical bytes are [`PatchRecord::encode`].
    pub fn to_value(&self) -> Value {
        let t = |s: &str| Value::Text(s.to_owned());
        let d = |d: &Digest| Value::serialized(d).expect("a digest serializes");
        let mut test = vec![(t("passed"), Value::Bool(self.passed))];
        if let Some(log) = &self.log {
            test.push((t("log"), d(log)));
        }
        let mut map = vec![
            (t("format"), Value::Integer(PATCH_FORMAT.into())),
            (
                t("intent"),
                Value::Array(self.intent.iter().map(|s| t(s)).collect()),
            ),
            (t("base"), d(&self.base)),
            (t("diff"), d(&self.diff)),
            (t("test"), Value::Map(test)),
        ];
        if let Some(agent) = &self.agent {
            map.push((t("agent"), t(agent)));
        }
        if let Some(created) = self.created {
            map.push((t("created"), Value::Integer(created.into())));
        }
        Value::Map(map)
    }

    /// The canonical encoding, as a manifest's: what is stored as a blob.
    pub fn encode(&self) -> Result<Vec<u8>, Fault> {
        cbor::encode(&self.to_value())
            .map_err(|e| Fault::new(Code::BadManifest, format!("patch record has {e}")))
    }

    /// The blobs the record names, which a depot checks are stored.
    pub fn blobs(&self) -> Vec<&Digest> {
        let mut blobs = vec![&self.diff];
        blobs.extend(&self.log);
        blobs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: u8) -> Digest {
        Digest::sha256(&[byte])
    }

    fn record() -> PatchRecord {
        PatchRecord {
            intent: vec!["make the button larger".into(), "and blue".into()],
            base: digest(1),
            diff: digest(2),
            passed: true,
            log: Some(digest(3)),
            agent: Some("an agent".into()),
            created: Some(1_796_500_000_000),
        }
    }

    #[test]
    fn a_record_round_trips_through_its_bytes() {
        let r = record();
        let bytes = r.encode().unwrap();
        assert_eq!(PatchRecord::decode(&bytes).unwrap(), r);
        assert_eq!(r.blobs(), vec![&r.diff, r.log.as_ref().unwrap()]);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let Value::Map(mut map) = record().to_value() else {
            unreachable!()
        };
        map.push((Value::Text("later".into()), Value::Bool(true)));
        let bytes = cbor::encode(&Value::Map(map)).unwrap();
        assert_eq!(PatchRecord::decode(&bytes).unwrap(), record());
    }

    #[test]
    fn a_broken_record_is_bad_manifest() {
        let with = |key: &str, v: Option<Value>| {
            let Value::Map(map) = record().to_value() else {
                unreachable!()
            };
            let mut map: Vec<_> = map
                .into_iter()
                .filter(|(k, _)| k.as_text() != Some(key))
                .collect();
            if let Some(v) = v {
                map.push((Value::Text(key.into()), v));
            }
            cbor::encode(&Value::Map(map)).unwrap()
        };
        let cases = [
            with("format", Some(Value::Integer(2.into()))),
            with("format", None),
            with("intent", Some(Value::Array(vec![]))),
            with("intent", Some(Value::Text("one".into()))),
            with("intent", Some(Value::Array(vec![Value::Integer(1.into())]))),
            with("base", None),
            with("diff", Some(Value::Text("x".into()))),
            with("test", None),
            with("test", Some(Value::Map(vec![]))),
            with("agent", Some(Value::Integer(1.into()))),
        ];
        for bytes in cases {
            let e = PatchRecord::decode(&bytes).unwrap_err();
            assert_eq!(e.code, Code::BadManifest, "{e}");
        }
        // The same record with its keys in another order: another encoding.
        let Value::Map(mut map) = record().to_value() else {
            unreachable!()
        };
        let canonical = cbor::encode(&Value::Map(map.clone())).unwrap();
        map.reverse();
        let mut other = Vec::new();
        ciborium::into_writer(&Value::Map(map), &mut other).unwrap();
        assert_ne!(other, canonical);
        let e = PatchRecord::decode(&other).unwrap_err();
        assert!(e.detail.contains("canonical"), "{e}");
        assert_eq!(
            PatchRecord::decode(&vec![0; MAX_PATCH_RECORD + 1])
                .unwrap_err()
                .code,
            Code::BadManifest
        );
    }
}
