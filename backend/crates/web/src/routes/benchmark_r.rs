use rocket::{get, response::content::RawHtml};

use prieco_benchmark::{
    latency,
    quality::{self, Judged},
};
use prieco_core::{colors, get_datetime};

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
p,dl{max-width:60rem;line-height:1.5;color:#424a53}\
dt{font-weight:600;color:#1f2328}\
dd{margin:0 0 .5rem 1rem}\
</style>";

/// Dataset groups: name prefix, title, what the group measures.
const GROUPS: [(&str, &str, &str); 4] = [
    (
        "msmarco",
        "MS MARCO",
        "Real Bing queries, short and keyword-like. The closest to what people type into PriEco.",
    ),
    (
        "beir_",
        "BEIR",
        "Search outside the web: science, medicine, finance, arguments and news. Shows whether ranking works in any domain.",
    ),
    (
        "bright_",
        "BRIGHT",
        "Long questions like LLM and MCP agents send, where the answer needs reasoning, not word matching. Low scores are normal here.",
    ),
    (
        "miracl_",
        "MIRACL",
        "Wikipedia questions in 18 languages, judged by native speakers. Shows search outside English, stemming included.",
    ),
];

/// Metric groups: title, columns, what they measure.
const METRIC_GROUPS: [(&str, usize, &str); 5] = [
    (
        "Top result",
        2,
        "Success@1 and MRR@10: is a relevant page first, and how high is the first one. What an agent reading one result gets.",
    ),
    (
        "First page",
        5,
        "nDCG@10, P@10, P2@10, ERR@10 and Success@10 (Hit@10): how good the top 10 are, by order and grade. P2@10 counts only highly relevant results, grade 2 or more. nDCG@10 is the score papers compare.",
    ),
    (
        "Recall",
        5,
        "Recall@20, Recall@50, MAP@20, R-Prec and bpref: how many relevant pages are found at all, what the reranker can still lift. The final ranking has 20 results, so its Recall@50 is its Recall@20. bpref counts the whole run and stage runs are longer, so compare it only between final rows.",
    ),
    (
        "Condensed",
        6,
        "nDCG@10, P@10, P2@10, Success@10, Recall@20 and Recall@50 with unjudged results removed first, so an unjudged page doesn't count as wrong. Closer to the true score when Judged@10 is low.",
    ),
    (
        "Data",
        2,
        "Judged@10: share of the top 10 that has a judgement, 1 minus Unjudged@10, low means true scores may be higher. Queries: queries scored.",
    ),
];

/// Metric columns in [METRIC_GROUPS] order.
const METRICS: [&str; 19] = [
    "Success@1",
    "MRR@10",
    "nDCG@10",
    "P@10",
    "P2@10",
    "ERR@10",
    "Success@10",
    "Recall@20",
    "Recall@50",
    "MAP@20",
    "R-Prec",
    "bpref",
    "nDCG@10",
    "P@10",
    "P2@10",
    "Success@10",
    "Recall@20",
    "Recall@50",
    "Judged@10",
];

#[get("/benchmark")]
pub async fn benchmark_r() -> RawHtml<String> {
    let evaluated = match tokio::task::spawn_blocking(quality::run).await {
        Ok(Ok(evaluated)) => evaluated,
        Ok(Err(e)) => {
            eprintln!(
                "{} {}Failed /benchmark!{} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                e
            );
            return RawHtml("Failed to load: Server error!".to_string());
        }
        Err(e) => {
            eprintln!(
                "{} {}Failed /benchmark!{} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                e
            );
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

    // Legend
    out.push_str("<p>Pages are cut to the crawler limits (title 60, description 160, content 500 characters), so scores are below published ones.</p><dl>");
    for (title, _, about) in METRIC_GROUPS {
        out.push_str(&format!("<dt>{}</dt><dd>{}</dd>", title, about));
    }
    out.push_str("</dl>");

    // Scores
    // Every metric of every run
    let rows: Vec<(&str, &str, [f64; 19], usize)> = evaluated
        .iter()
        .map(|(dataset, set, judged)| {
            let condensed: Vec<Judged> = judged
                .iter()
                .map(|query| Judged {
                    ranked: query
                        .ranked
                        .iter()
                        .filter(|g| g.is_some())
                        .copied()
                        .collect(),
                    ..query.clone()
                })
                .collect();

            (
                *dataset,
                set.as_str(),
                [
                    quality::metrics::success(judged, 1),
                    quality::metrics::mrr(judged, 10),
                    quality::metrics::ndcg(judged, 10),
                    quality::metrics::precision(judged, 10, 1),
                    quality::metrics::precision(judged, 10, 2),
                    quality::metrics::err(judged, 10),
                    quality::metrics::success(judged, 10),
                    quality::metrics::recall(judged, 20),
                    quality::metrics::recall(judged, 50),
                    quality::metrics::map(judged, 20),
                    quality::metrics::r_precision(judged),
                    quality::metrics::bpref(judged),
                    quality::metrics::ndcg(&condensed, 10),
                    quality::metrics::precision(&condensed, 10, 1),
                    quality::metrics::precision(&condensed, 10, 2),
                    quality::metrics::success(&condensed, 10),
                    quality::metrics::recall(&condensed, 20),
                    quality::metrics::recall(&condensed, 50),
                    quality::metrics::judged_at(judged, 10),
                ],
                judged.len(),
            )
        })
        .collect();
    let mut header = String::from("<tr><th rowspan=\"2\">Set</th>");
    for (title, columns, _) in METRIC_GROUPS {
        header.push_str(&format!("<th colspan=\"{}\">{}</th>", columns, title));
    }
    header.push_str("</tr><tr>");
    for name in METRICS {
        header.push_str(&format!("<th>{}</th>", name));
    }
    header.push_str("<th>Queries</th></tr>");

    for (prefix, title, about) in GROUPS {
        let group: Vec<&(&str, &str, [f64; 19], usize)> = rows
            .iter()
            .filter(|row| row.0.starts_with(prefix))
            .collect();
        if group.is_empty() {
            continue;
        }
        out.push_str(&format!("<h1>{}</h1><p>{}</p>", title, about));

        // Group summary
        // Mean nDCG@10, Success@1 and Recall@20 of the group's datasets per stage
        let mut summary: Vec<(&str, [f64; 3], usize)> = Vec::new();
        for stage in std::iter::once("final").chain(quality::STAGES) {
            let stage_rows: Vec<&&(&str, &str, [f64; 19], usize)> = group
                .iter()
                .filter(|row| row.1.split_once('.').map_or("final", |(_, s)| s) == stage)
                .collect();
            if stage_rows.is_empty() {
                continue;
            }

            let count = stage_rows.len() as f64;
            let mut means = [0.0; 3];
            for row in &stage_rows {
                means[0] += row.2[2] / count;
                means[1] += row.2[0] / count;
                means[2] += row.2[7] / count;
            }
            summary.push((stage, means, stage_rows.len()));
        }
        out.push_str("<h3>Summary</h3><table><tr><th>Stage</th><th>nDCG@10</th><th>Success@1</th><th>Recall@20</th><th>Datasets</th></tr>");
        for (stage, means, count) in &summary {
            out.push_str(&format!("<tr><td>{}</td>", stage));
            for mean in means {
                out.push_str(&format!("<td>{:.4}</td>", mean));
            }
            out.push_str(&format!("<td>{}</td></tr>", count));
        }
        out.push_str("</table>");

        // Datasets
        for table in group.chunk_by(|a, b| a.0 == b.0) {
            let dataset = table[0].0;
            let compare = if dataset.starts_with("bright_") {
                "https://arxiv.org/abs/2407.12883"
            } else if dataset.starts_with("beir_") {
                "https://arxiv.org/abs/2104.08663"
            } else if dataset.starts_with("miracl_") {
                "https://arxiv.org/abs/2210.09984"
            } else {
                "https://microsoft.github.io/MSMARCO-Document-Ranking-Submissions/leaderboard/"
            };
            out.push_str(&format!(
                "<h3><a class=\"link\" href=\"{}\">{}</a></h3><table>",
                compare, dataset
            ));
            out.push_str(&header);

            for (_, set, metrics, queries) in table {
                out.push_str(&format!("<tr><td>{}</td>", set));
                for metric in metrics {
                    out.push_str(&format!("<td>{:.4}</td>", metric));
                }
                out.push_str(&format!("<td>{}</td></tr>", queries));
            }
            out.push_str("</table>");
        }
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
