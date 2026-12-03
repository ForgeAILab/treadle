use super::error::Failure;
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementRef {
    snapshot: Option<String>,
    pub index: usize,
}
impl From<usize> for ElementRef {
    fn from(index: usize) -> Self {
        Self {
            snapshot: None,
            index,
        }
    }
}
impl std::str::FromStr for ElementRef {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let (snapshot, index) = match value.split_once(':') {
            Some((snapshot, index)) => {
                ensure!(
                    !snapshot.is_empty()
                        && snapshot
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "expected <snapshot>:<index>"
                );
                (Some(snapshot.to_owned()), index)
            }
            None => (None, value),
        };
        ensure!(
            !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()),
            "element index must be nonnegative"
        );
        Ok(Self {
            snapshot,
            index: index.parse()?,
        })
    }
}
impl ElementRef {
    pub(super) fn check_snapshot(&self, current: &str) -> Result<()> {
        if self.snapshot.as_deref().is_some_and(|id| id != current) {
            return Err(Failure::safe(
                "snapshot_mismatch",
                "element reference is from another snapshot; run cua ax again",
            )
            .into());
        }
        Ok(())
    }
}
impl Serialize for ElementRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.snapshot {
            Some(id) => serializer.serialize_str(&format!("{id}:{}", self.index)),
            None => serializer.serialize_u64(self.index as u64),
        }
    }
}
impl<'de> Deserialize<'de> for ElementRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Index(usize),
            Qualified(String),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Index(index) => Ok(index.into()),
            Wire::Qualified(value) => value.parse().map_err(serde::de::Error::custom),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn refs_round_trip_and_cannot_cross_snapshots() {
        for value in [json!(7), json!("s123:7")] {
            let reference: ElementRef = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(reference.index, 7);
            assert_eq!(serde_json::to_value(&reference).unwrap(), value);
            reference.check_snapshot("s123").unwrap();
        }
        let reference: ElementRef = "old:7".parse().unwrap();
        let error = reference.check_snapshot("new").unwrap_err();
        assert_eq!(crate::cua::error_value(&error)["code"], "snapshot_mismatch");
        for value in [
            json!(-1),
            json!("s:"),
            json!(":7"),
            json!("s:7:8"),
            json!("s:-1"),
            json!({}),
        ] {
            assert!(serde_json::from_value::<ElementRef>(value).is_err());
        }
    }
}
