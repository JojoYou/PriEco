//! Tests for constants, plain data structures and their (de)serialization in prieco_core

use std::collections::HashMap;

use prieco_core_query::{Bang, EntityRegistry, EntityType, GeoCoords, QueryIntent, TaggedEntity};

/* ───────────────────────────── result structs ───────────────────────────── */

#[test]
fn bang_deserializes() {
    let b: Bang = serde_json::from_str(
        r#"{"d":"github.com","t":"gh","u":"https://github.com/search?q={{{s}}}"}"#,
    )
    .unwrap();
    assert_eq!(b.t, "gh");
    assert_eq!(b.d, "github.com");
    assert!(b.u.contains("{{{s}}}"));
    assert!(serde_json::from_str::<Bang>(r#"{"d":"x","t":"y"}"#).is_err());
}

/* ───────────────────────────── enums ───────────────────────────── */

#[test]
fn query_intents_are_distinct_values() {
    let all = [
        QueryIntent::Informational,
        QueryIntent::Transactional,
        QueryIntent::CommercialInvestigation,
        QueryIntent::Navigational,
        QueryIntent::Local,
        QueryIntent::Unknown,
    ];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(i == j, a == b);
        }
    }
}

#[test]
fn entity_types_are_distinct() {
    assert_ne!(EntityType::PersonName, EntityType::Business);
    assert_ne!(EntityType::Business, EntityType::Place);
    assert_ne!(EntityType::PersonName, EntityType::Place);
}

#[test]
fn tagged_entity_clone() {
    let t = TaggedEntity {
        range: 3..9,
        entity_type: EntityType::Place,
        matched_text: "london".into(),
    };
    let c = t.clone();
    assert_eq!(c.range, 3..9);
    assert_eq!(c.entity_type, EntityType::Place);
    assert_eq!(c.matched_text, "london");
}

/* ───────────────────────────── entity registry ───────────────────────────── */

fn registry() -> EntityRegistry {
    let mut places = HashMap::new();
    places.insert(
        "Bratislava".to_string(),
        vec![GeoCoords {
            country: "sk".into(),
            lon: 17.1077,
            lat: 48.1486,
        }],
    );
    places.insert(
        "Springfield".to_string(),
        vec![
            GeoCoords {
                country: "us".into(),
                lon: -89.65,
                lat: 39.78,
            },
            GeoCoords {
                country: "au".into(),
                lon: 152.9,
                lat: -27.7,
            },
        ],
    );
    EntityRegistry { places }
}

#[test]
fn entity_registry_json_roundtrip() {
    let reg = registry();
    let back: EntityRegistry = serde_json::from_str(&serde_json::to_string(&reg).unwrap()).unwrap();
    assert_eq!(back.places.len(), 2);
    assert_eq!(back.places["Springfield"].len(), 2);
    assert_eq!(back.places["Bratislava"][0].country, "sk");
}

#[test]
fn entity_registry_rkyv_roundtrip_and_validation() {
    let reg = registry();
    let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&reg).unwrap();
    let archived =
        rkyv::access::<rkyv::Archived<EntityRegistry>, rkyv::rancor::Error>(&bytes).unwrap();
    assert_eq!(archived.places.len(), 2);
    let b = archived.places.get("Bratislava").unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].country.as_str(), "sk");
    assert!((b[0].lat.to_native() - 48.1486).abs() < 1e-4);
    assert!(
        archived.places.get("bratislava").is_none(),
        "keys are case sensitive"
    );
}

#[test]
fn entity_registry_rkyv_rejects_garbage() {
    let garbage = vec![0xAAu8; 64];
    assert!(rkyv::access::<rkyv::Archived<EntityRegistry>, rkyv::rancor::Error>(&garbage).is_err());
}
