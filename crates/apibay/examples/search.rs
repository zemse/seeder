//! Search apibay and print results with their magnet links.
//!
//! ```sh
//! cargo run -p apibay --example search -- "ubuntu"
//! # against a mirror:
//! APIBAY_BASE=https://apibay.example cargo run -p apibay --example search -- ubuntu
//! ```

#[tokio::main]
async fn main() -> apibay::Result<()> {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "ubuntu".to_string());
    let client = match std::env::var("APIBAY_BASE") {
        Ok(base) if !base.is_empty() => apibay::Client::with_base_url(base),
        _ => apibay::Client::new(),
    };

    let results = client.search(&query).await?;
    println!("{} results for {query:?}\n", results.len());
    for t in results.iter().take(25) {
        let cat = t.category_label().unwrap_or("?");
        println!(
            "↑{:<5} {:>9}  [{cat}]  {}",
            t.seeders,
            human_size(t.size),
            t.name
        );
        println!("       {}", t.magnet());
    }
    Ok(())
}

fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}
