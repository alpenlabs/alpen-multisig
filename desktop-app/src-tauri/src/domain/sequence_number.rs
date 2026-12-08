use serde::{Deserialize, Deserializer, Serializer};

/// Use decimal text for numbers that the webview cannot represent exactly.
pub fn serialize<S: Serializer>(number: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    if *number < (1 << 53) {
        return serializer.serialize_u64(*number);
    }

    serializer.collect_str(number)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum SequenceNumberInput {
    Number(u64),
    Decimal(String),
}

impl SequenceNumberInput {
    pub fn parse(self) -> Result<u64, String> {
        match self {
            Self::Number(number) if number < (1 << 53) => Ok(number),
            Self::Number(_) => Err("Use decimal text for this sequence number.".into()),
            Self::Decimal(text) => text.parse().map_err(|_| "Invalid sequence number.".into()),
        }
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    SequenceNumberInput::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

#[derive(serde::Serialize)]
#[serde(transparent)]
pub struct SequenceNumberOutput(#[serde(serialize_with = "serialize")] pub u64);
