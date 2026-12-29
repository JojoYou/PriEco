use rocket::{get, response::content::RawHtml};

use prieco_benchmark::{latency, quality};
use prieco_core::colors;

/// Page style: bordered tables, padded cells, shaded header.
const STYLE: &str = "<style>\
body{font-family:system-ui,sans-serif;margin:2rem;color:#1f2328;background:#fff}\
h1{font-size:1.4rem;margin:2.5rem 0 .75rem}\
h3{font-size:1.1rem;margin:1.75rem 0 .5rem}\
table{border-collapse:collapse;margin-bottom:1.25rem;font-variant-numeric:tabular-nums}\
th,td{border:1px solid #d0d7de;padding:.45rem .85rem;text-align:right}\
th{background:#eef1f5;font-weight:600}\
th:first-child,td:first-child{text-align:left}\
tr:hover td{filter:brightness(.96)}\
.link{color:#1a0dab;text-decoration:none}\
.link:hover{text-decoration:underline}\
</style>";

/// Score cell tinted from red at 0 to green at 1.
fn score_cell(value: f64) -> String {
    let hue = (value.clamp(0.0, 1.0) * 120.0).round() as u32;
    format!(
        "<td style=\"background:hsl({},70%,88%)\">{:.4}</td>",
        hue, value
    )
}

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
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"><title>Benchmark</title>",
    );
    out.push_str(STYLE);
    out.push_str("</head><body>");

    let mut last_dataset = "";
    for (dataset, set, judged) in &evaluated {
        if *dataset != last_dataset {
            if !last_dataset.is_empty() {
                out.push_str("</table>");
            }

            let compare = if dataset.starts_with("bright_") {
                "https://arxiv.org/abs/2407.12883"
            } else if dataset.starts_with("beir_") {
                "https://arxiv.org/abs/2104.08663"
            } else {
                "https://microsoft.github.io/MSMARCO-Document-Ranking-Submissions/leaderboard/"
            };

            out.push_str(&format!("<h1><a class=\"link\" href=\"{}\">{}</a></h1>", compare, dataset));
            out.push_str("<table><tr><th>Set</th><th>nDCG@10</th><th>MRR@10</th><th>MAP@20</th><th>P@10</th><th>Recall@20</th><th>Success@1</th><th>Success@10</th><th>Judged@10</th><th>R-Prec</th><th>ERR@10</th><th>bpref</th><th>Queries</th></tr>");
            last_dataset = dataset;
        }
        out.push_str(&format!(
            "<tr><td>{}</td>{}{}{}{}{}{}{}{}{}<td>{:.4}</td>{}<td>{}</td></tr>",
            set,
            score_cell(quality::metrics::ndcg(judged, 10)),
            score_cell(quality::metrics::mrr(judged, 10)),
            score_cell(quality::metrics::map(judged, 20)),
            score_cell(quality::metrics::precision(judged, 10)),
            score_cell(quality::metrics::recall(judged, 20)),
            score_cell(quality::metrics::success(judged, 1)),
            score_cell(quality::metrics::success(judged, 10)),
            score_cell(quality::metrics::judged_at(judged, 10)),
            score_cell(quality::metrics::r_precision(judged)),
            quality::metrics::err(judged, 10),
            score_cell(quality::metrics::bpref(judged)),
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
