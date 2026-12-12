use rocket::{get, response::content::RawHtml};

use prieco_benchmark::{latency, quality};
use prieco_core::colors;

#[get("/benchmark")]
pub async fn benchmark_r() -> RawHtml<String> {
    let evaluated = match tokio::task::spawn_blocking(quality::run).await {
        Ok(Ok(evaluated)) => evaluated,
        Ok(Err(e)) => {
            eprintln!("{}Failed /benchmark!{} {}", colors::RED, colors::RESET, e);
            return RawHtml("Failed to load: Server error!".to_string());
        }
        Err(e) => {
            eprintln!("{}Failed /benchmark!{} {}", colors::RED, colors::RESET, e);
            return RawHtml("Failed to load: Server error!".to_string());
        }
    };
    let work = tokio::task::spawn_blocking(latency::work::work)
        .await
        .unwrap_or_default();

    let mut out = String::from(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"><title>Benchmark</title></head><body>",
    );

    let mut last_dataset = "";
    for (dataset, set, judged) in &evaluated {
        if *dataset != last_dataset {
            if !last_dataset.is_empty() {
                out.push_str("</table>");
            }
            out.push_str(&format!("<h1>{}</h1>", dataset));
            out.push_str("<table><tr><th>Set</th><th>nDCG@10</th><th>MRR@10</th><th>Recall@20</th><th>Queries</th></tr>");
            last_dataset = dataset;
        }
        out.push_str(&format!(
            "<tr><td>{}</td><td>{:.4}</td><td>{:.4}</td><td>{:.4}</td><td>{}</td></tr>",
            set,
            quality::metrics::ndcg(judged, 10),
            quality::metrics::mrr(judged, 10),
            quality::metrics::recall(judged, 20),
            judged.len()
        ));
    }
    if !last_dataset.is_empty() {
        out.push_str("</table>");
    }

    out.push_str("<h1>Latency</h1>");
    for (set, columns) in &work {
        out.push_str(&format!("<h3>{}</h3>", set));
        out.push_str("<table><tr><th>Stage</th><th>p50 ms</th><th>p95 ms</th><th>p99 ms</th><th>Queries</th></tr>");
        for (key, name) in latency::time::STAGES {
            let Some((_, ns)) = columns.iter().find(|(column, _)| column == key) else {
                continue;
            };
            out.push_str(&format!(
                "<tr><td>{}</td><td>{:.0}</td><td>{:.0}</td><td>{:.0}</td><td>{}</td></tr>",
                name,
                latency::time::percentile(ns, 50.0) / 1e6,
                latency::time::percentile(ns, 95.0) / 1e6,
                latency::time::percentile(ns, 99.0) / 1e6,
                ns.len()
            ));
        }
        out.push_str("</table>");

        out.push_str("<table><tr><th>Work per query</th><th>Mean</th><th>p50</th><th>p95</th><th>p99</th></tr>");
        for (column, values) in columns {
            if latency::time::STAGES.iter().any(|(key, _)| key == column) {
                continue;
            }
            let (name, unit) = if let Some(name) = column.strip_suffix("_ns") {
                (format!("{} ms", name), 1e6)
            } else if let Some(name) = column.strip_suffix("_bytes") {
                (format!("{} MB", name), 1e6)
            } else {
                (column.clone(), 1.0)
            };
            out.push_str(&format!(
                "<tr><td>{}</td><td>{:.1}</td><td>{:.1}</td><td>{:.1}</td><td>{:.1}</td></tr>",
                name,
                latency::time::average(values) / unit,
                latency::time::percentile(values, 50.0) / unit,
                latency::time::percentile(values, 95.0) / unit,
                latency::time::percentile(values, 99.0) / unit
            ));
        }
        out.push_str("</table>");
    }

    out.push_str("</body></html>");
    RawHtml(out)
}
