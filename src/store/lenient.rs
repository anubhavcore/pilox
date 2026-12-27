//! Reads as much as possible of a damaged JSON record (settings.json, ARCHITECTURE §2): one bad
//! value costs that value, not the user's whole file. Used only after the plain parse failed.
//! Pure.

use serde::de::{DeserializeOwned, Deserializer as _, MapAccess, Visitor};
use serde_json::{Deserializer, Map, Value};

/// Collects a JSON object's entries up to the first syntax error (a file cut short).
struct Entries<'a>(&'a mut Map<String, Value>);

impl<'de> Visitor<'de> for Entries<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((k, v)) = map.next_entry()? {
            self.0.insert(k, v);
        }
        Ok(())
    }
}

/// `T` from whatever of `bytes` it accepts; everything else keeps `T`'s default.
pub fn read<T: DeserializeOwned + Default>(bytes: &[u8]) -> T {
    let mut found = Map::new();
    // The error only says where the readable part ended.
    let _ = Deserializer::from_slice(bytes).deserialize_map(Entries(&mut found));
    fit(Value::Object(found), &|v| T::deserialize(v).is_ok())
        .and_then(|v| T::deserialize(v).ok())
        .unwrap_or_default()
}

/// The largest part of `v` that `fits` accepts: records and lists are taken apart, and what is
/// refused on its own is left out. None when nothing of it does.
fn fit(v: Value, fits: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if fits(&v) {
        return Some(v);
    }
    match v {
        Value::Object(m) => {
            let mut kept = Map::new();
            let mut left: Vec<(String, Value)> = m.into_iter().collect();
            // A record can need one key before it accepts another: again until none is added.
            loop {
                let before = left.len();
                left.retain(|(k, v)| {
                    let mut with = kept.clone();
                    with.insert(k.clone(), v.clone());
                    let with = Value::Object(with);
                    if !fits(&with) {
                        return true;
                    }
                    kept.insert(k.clone(), v.clone());
                    false
                });
                if left.is_empty() || left.len() == before {
                    break;
                }
            }
            for (k, v) in left {
                let part = fit(v, &|c| {
                    let mut with = kept.clone();
                    with.insert(k.clone(), c.clone());
                    fits(&Value::Object(with))
                });
                if let Some(c) = part {
                    kept.insert(k, c);
                }
            }
            Some(Value::Object(kept)).filter(fits)
        }
        Value::Array(a) => {
            let mut kept: Vec<Value> = Vec::with_capacity(a.len());
            for v in a {
                let part = fit(v, &|c| {
                    let mut with = kept.clone();
                    with.push(c.clone());
                    fits(&Value::Array(with))
                });
                kept.extend(part);
            }
            Some(Value::Array(kept)).filter(fits)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Plate {
        #[default]
        Clear,
        Dark,
    }

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(default)]
    struct Item {
        name: String,
        plate: Plate,
        size: u8,
    }

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(default)]
    struct Record {
        on: bool,
        items: Vec<Item>,
        one: Option<Item>,
    }

    fn item(name: &str, plate: Plate, size: u8) -> Item {
        Item {
            name: name.into(),
            plate,
            size,
        }
    }

    #[test]
    fn one_bad_value_costs_only_itself() {
        let r: Record = read(
            br#"{"on":true,
                 "items":[{"name":"a","plate":"amber","size":3},{"name":"b","plate":"dark"},7],
                 "one":{"size":999,"name":"c"}}"#,
        );
        assert!(r.on);
        // The unknown plate and the size out of range fall back; their neighbours stay.
        assert_eq!(
            r.items,
            [item("a", Plate::Clear, 3), item("b", Plate::Dark, 0)]
        );
        assert_eq!(r.one, Some(item("c", Plate::Clear, 0)));
    }

    #[test]
    fn a_file_cut_short_keeps_what_came_before() {
        let r: Record = read(br#"{"on":true,"items":[{"name":"a"}],"one":{"name":"c"#);
        assert!(r.on);
        assert_eq!(r.items, [item("a", Plate::Clear, 0)]);
        assert_eq!(r.one, None);
    }

    #[test]
    fn a_record_that_needs_a_key_still_loads() {
        #[derive(Debug, PartialEq, Deserialize)]
        struct Strict {
            id: u8,
            #[serde(default)]
            plate: Plate,
        }
        #[derive(Debug, Default, Deserialize)]
        #[serde(default)]
        struct Holder {
            list: Vec<Strict>,
        }
        let h: Holder = read(
            br#"{"list":[{"plate":"dark","id":1},{"plate":"amber","id":2},{"plate":"dark"}]}"#,
        );
        let (clear, dark) = (Plate::Clear, Plate::Dark);
        let want = [
            Strict { id: 1, plate: dark },
            Strict {
                id: 2,
                plate: clear,
            },
        ];
        assert_eq!(h.list, want, "one without its id is nothing");
    }

    #[test]
    fn nothing_readable_is_the_default() {
        for bytes in [&b""[..], b"\0\0\0\0", b"[1,2]", b"\"x\"", b"{"] {
            assert_eq!(read::<Record>(bytes), Record::default(), "{bytes:?}");
        }
    }
}
