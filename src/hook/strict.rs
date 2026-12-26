use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub(crate) fn decode(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice::<Unique>(bytes).map(|value| value.0)
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        decoder.deserialize_any(UniqueVisitor).map(Self)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without duplicate keys")
    }

    fn visit_map<Entries: MapAccess<'de>>(
        self,
        mut entries: Entries,
    ) -> Result<Value, Entries::Error> {
        let mut object = Map::new();
        while let Some(key) = entries.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(Error::custom("duplicate JSON key"));
            }
            object.insert(key, entries.next_value::<Unique>()?.0);
        }
        Ok(Value::Object(object))
    }

    fn visit_seq<Items: SeqAccess<'de>>(self, mut items: Items) -> Result<Value, Items::Error> {
        let mut values = Vec::new();
        while let Some(item) = items.next_element::<Unique>()? {
            values.push(item.0);
        }
        Ok(Value::Array(values))
    }

    fn visit_unit<Failure>(self) -> Result<Value, Failure> {
        Ok(Value::Null)
    }

    fn visit_bool<Failure>(self, value: bool) -> Result<Value, Failure> {
        Ok(value.into())
    }

    fn visit_str<Failure>(self, value: &str) -> Result<Value, Failure> {
        Ok(value.into())
    }

    fn visit_i64<Failure>(self, value: i64) -> Result<Value, Failure> {
        Ok(value.into())
    }

    fn visit_u64<Failure>(self, value: u64) -> Result<Value, Failure> {
        Ok(value.into())
    }

    fn visit_f64<Failure>(self, value: f64) -> Result<Value, Failure> {
        Ok(value.into())
    }
}
