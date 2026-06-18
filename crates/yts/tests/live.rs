//! Live integration tests against the real YTS API. Ignored by default — run
//! with `cargo test -p yts --test live -- --ignored` (needs `yts.mx` reachable;
//! some networks/ISPs DNS-block it).

use yts::Client;

#[tokio::test]
#[ignore = "hits the live YTS API"]
async fn search_returns_movies_with_torrents() {
    let movies = Client::new().search("batman").await.expect("search");
    assert!(!movies.is_empty());
    assert!(movies.iter().all(|m| !m.title.is_empty()));
    let m = movies
        .iter()
        .find(|m| !m.torrents.is_empty())
        .expect("a movie with torrents");
    assert!(m.year > 1900);
    for magnet in m.magnets() {
        assert!(magnet.starts_with("magnet:?xt=urn:btih:"));
    }
}

#[tokio::test]
#[ignore = "hits the live YTS API"]
async fn movie_details_resolves() {
    let movies = Client::new().search("inception").await.expect("search");
    let id = movies.first().expect("a result").id;
    let movie = Client::new().movie_details(id).await.expect("details");
    assert_eq!(movie.id, id);
}
