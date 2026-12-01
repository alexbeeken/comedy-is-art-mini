//! Improv: the seed deck, the three pages, the deck API and the auth gates.

use std::collections::HashSet;

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use serde_json::Value;

const SEED: &str = include_str!("../seeds/improv.json");

const PAGES: [(&str, &str); 3] = [
    ("/improv/games", "games"),
    ("/improv/warmups", "warmups"),
    ("/improv/suggestions", "suggestions"),
];

fn seed() -> Value {
    serde_json::from_str(SEED).expect("seeds/improv.json must parse")
}

fn text(v: &Value, key: &str) -> String {
    let s = v[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing {key}"))
        .trim();
    assert!(!s.is_empty(), "empty {key}");
    s.to_string()
}

#[test]
fn seed_meets_minimum_counts_without_duplicates() {
    let d = seed();

    let games = d["games"].as_array().expect("games array");
    assert!(
        games.len() >= 40,
        "need at least 40 games, have {}",
        games.len()
    );
    let mut names = HashSet::new();
    for g in games {
        let name = text(g, "name");
        text(g, "players");
        text(g, "how");
        assert!(names.insert(name.to_lowercase()), "duplicate game {name}");
    }

    let warmups = d["warmups"].as_array().expect("warmups array");
    assert!(
        warmups.len() >= 30,
        "need at least 30 warm-ups, have {}",
        warmups.len()
    );
    for w in warmups {
        let name = text(w, "name");
        text(w, "how");
        assert!(names.insert(name.to_lowercase()), "duplicate name {name}");
    }

    for list in [
        "locations",
        "relationships",
        "occupations",
        "objects",
        "emotions",
        "first_lines",
    ] {
        let items = d["suggestions"][list]
            .as_array()
            .unwrap_or_else(|| panic!("missing suggestions.{list}"));
        assert!(
            items.len() >= 80,
            "{list} has {} entries, need 80",
            items.len()
        );
        let mut seen = HashSet::new();
        for item in items {
            let s = item
                .as_str()
                .expect("suggestion is a string")
                .trim()
                .to_lowercase();
            assert!(!s.is_empty(), "empty entry in {list}");
            assert!(seen.insert(s.clone()), "duplicate {s} in {list}");
        }
    }
}

#[tokio::test]
async fn owner_pages_render_without_inline_code() {
    let app = TestApp::new();
    let owner = app.owner();
    for (path, kind) in PAGES {
        let res = owner.get(path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert!(
            res.body.contains(&format!("data-improv=\"{kind}\"")),
            "{path}"
        );
        assert!(
            res.body.contains("id=\"timer-slot\""),
            "{path} lacks the nav"
        );
        assert!(
            res.body.contains("/static/js/improv.js"),
            "{path} lacks its script"
        );
        assert!(
            !res.body.contains("<script>"),
            "{path} has an inline script"
        );
        assert!(
            !res.body.contains(" style=\""),
            "{path} has a style attribute"
        );
    }
    let games = owner.get("/improv/games").await;
    assert!(games.body.contains("data-shuffle"));
    assert!(games.body.contains("data-minutes"));
    assert!(games.body.contains("<option value=\"5\">"));
    let sugg = owner.get("/improv/suggestions").await;
    assert_eq!(sugg.body.matches("data-cat=").count(), 6);
    assert!(sugg.body.contains("data-shuffle-all"));
}

#[tokio::test]
async fn api_returns_the_deck_to_owners() {
    let app = TestApp::new();
    let owner = app.owner();
    let res = owner.get("/api/improv/deck").await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body, seed());
    assert!(body["games"].as_array().unwrap().len() >= 40);
}

#[tokio::test]
async fn improv_requires_an_owner() {
    let app = TestApp::new();
    let anon = app.anon();
    for (path, _) in PAGES {
        assert!(anon.get(path).await.redirects_to("/signin"), "{path}");
    }
    let res = anon.get("/api/improv/deck").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.json()["error"].is_string());

    let tech = app.guest(GuestKind::Tech, None, &[]);
    for (path, _) in PAGES {
        assert!(tech.get(path).await.redirects_to("/g"), "{path}");
    }
    assert_eq!(
        tech.api(Method::GET, "/api/improv/deck", None).await.status,
        StatusCode::FORBIDDEN
    );
}
