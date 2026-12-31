//! # Metrics
//!
//! Scores of [Judged] queries.

use super::Judged;

/// Highest grade of the ERR gain, same as TREC 'gdeval'.
const ERR_MAX_GRADE: i32 = 4;

/// Mean nDCG@k: how close the top k is to the best possible order, graded and position weighted.
pub fn ndcg(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum = 0.0;
    for Judged { ranked, ideal, .. } in judged {
        let mut dcg: f64 = 0.0;
        for (i, grade) in ranked.iter().take(k).enumerate() {
            let rank = i as f64 + 1.0;

            // CG@K
            // Adds up together relevancy of retrieved documents
            // example CG@5 = 0 + 3 + 0 + 2 + 0 = 5
            dcg += grade.unwrap_or(0) as f64

            // DCG@K
            // Σ ( relevance_i / log2(rank_i + 1) )   for i = 1 to K
            // example DCG@5 = 0 + 1.89 + 0 + 0.86 + 0 = 2.75
            / (rank +1.0).log2();
        }

        // nDCG@K
        // = DCG@K / IDCG@K
        // IDCG@K = DCG of ideal order of document
        let mut idcg: f64 = 0.0;
        for (i, grade) in ideal.iter().take(k).enumerate() {
            let rank = i as f64 + 1.0;
            idcg += *grade as f64 / (rank + 1.0).log2();
        }

        if idcg > 0.0 {
            sum += dcg / idcg;
        }
    }

    sum / judged.len() as f64
}

/// Mean reciprocal rank: how high the first relevant result is, 1 / its rank, 0 when not in the top k.
pub fn mrr(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged { ranked, .. } in judged {
        // RR
        // = 1 / rank of the first relevant result, 0 when none is in the top k
        for (i, grade) in ranked.iter().take(k).enumerate() {
            if grade.is_some_and(|g| g >= 1) {
                let rank = i as f64 + 1.0;
                sum += 1.0 / rank;
                break;
            }
        }
    }

    // MRR
    // = (1/N) * Σ RR
    sum / judged.len() as f64
}

/// Mean recall@k: share of all relevant documents in the qrels that are in the top k.
///
/// Coverage, capped by the number of returned results.
pub fn recall(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged {
        ranked, relevant, ..
    } in judged
    {
        // Relevant results in top K
        let mut found: usize = 0;
        for grade in ranked.iter().take(k) {
            if grade.is_some_and(|g| g >= 1) {
                found += 1;
            }
        }

        // Recall@K
        // = found / all relevant in qrels
        if *relevant > 0 {
            sum += found as f64 / *relevant as f64;
        }
    }

    sum / judged.len() as f64
}

/// Mean precision@k: share of the top k with at least `grade`, divided by k even when fewer results came back.
///
/// Junk in the results. Grade 1 is P@k, grade 2 is P2@k, only highly relevant results.
pub fn precision(judged: &[Judged], k: usize, grade: u8) -> f64 {
    if judged.is_empty() || k == 0 {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged { ranked, .. } in judged {
        // Relevant results in top K
        let mut found: usize = 0;
        for result in ranked.iter().take(k) {
            if result.is_some_and(|g| g >= grade) {
                found += 1;
            }
        }

        // Precision@K
        // = found / K
        sum += found as f64 / k as f64;
    }

    sum / judged.len() as f64
}

/// Mean average precision@k: precision at every relevant rank, summed and divided by all relevant documents.
///
/// Rewards placing every relevant document high, not only the first.
pub fn map(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged {
        ranked, relevant, ..
    } in judged
    {
        // AP@K
        // = (1/R) * Σ P@i at every rank i that is relevant
        let mut found: usize = 0;
        let mut precisions: f64 = 0.0;
        for (i, grade) in ranked.iter().take(k).enumerate() {
            if grade.is_some_and(|g| g >= 1) {
                found += 1;
                let rank = i as f64 + 1.0;
                precisions += found as f64 / rank;
            }
        }

        if *relevant > 0 {
            sum += precisions / *relevant as f64;
        }
    }

    // MAP
    // = (1/N) * Σ AP
    sum / judged.len() as f64
}

/// Success@k: share of queries with at least one relevant result in the top k.
///
/// Did the user find anything useful at all.
pub fn success(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    // Success@K
    // = queries with a relevant result in top K / N
    let mut hits: usize = 0;
    for Judged { ranked, .. } in judged {
        if ranked.iter().take(k).any(|g| g.is_some_and(|g| g >= 1)) {
            hits += 1;
        }
    }

    hits as f64 / judged.len() as f64
}

/// Mean judged@k: share of the top k that has a judgement in the qrels, relevant or not.
///
/// Not a quality score, a low value means the other metrics underestimate.
pub fn judged_at(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() || k == 0 {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged { ranked, .. } in judged {
        // Judged@K
        // = results in top K with a judgement, relevant or not / K
        let known = ranked.iter().take(k).filter(|g| g.is_some()).count();
        sum += known as f64 / k as f64;
    }

    sum / judged.len() as f64
}

/// Mean R-precision: precision at rank R, R = number of relevant documents of the query.
///
/// Precision that adapts to how many relevant documents exist, capped by the number of returned results.
pub fn r_precision(judged: &[Judged]) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged {
        ranked, relevant, ..
    } in judged
    {
        // R-Precision
        // = relevant results in top R / R
        if *relevant == 0 {
            continue;
        }

        let mut found: usize = 0;
        for grade in ranked.iter().take(*relevant) {
            if grade.is_some_and(|g| g >= 1) {
                found += 1;
            }
        }

        sum += found as f64 / *relevant as f64;
    }

    sum / judged.len() as f64
}

/// Mean ERR@k: chance-weighted 1 / rank where a user stops, satisfied by a result with probability by its grade.
///
/// Graded version of reciprocal rank, a highly relevant result early ends the search.
pub fn err(judged: &[Judged], k: usize) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let max_gain = 2f64.powi(ERR_MAX_GRADE);
    let mut sum: f64 = 0.0;
    for Judged { ranked, .. } in judged {
        // ERR@K
        // = Σ (1 / rank) * satisfied(rank) * Π not satisfied above
        // satisfied = (2^grade - 1) / 2^max grade
        let mut err: f64 = 0.0;
        let mut not_satisfied: f64 = 1.0;
        for (i, grade) in ranked.iter().take(k).enumerate() {
            let rank = i as f64 + 1.0;
            let grade = grade.unwrap_or(0).min(ERR_MAX_GRADE as u8) as i32;
            let satisfied = (2f64.powi(grade) - 1.0) / max_gain;

            err += not_satisfied * satisfied / rank;
            not_satisfied *= 1.0 - satisfied;
        }

        sum += err;
    }

    sum / judged.len() as f64
}

/// Mean bpref: how often relevant results are ranked above judged non-relevant ones, unjudged results are ignored.
pub fn bpref(judged: &[Judged]) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }

    let mut sum: f64 = 0.0;
    for Judged {
        ranked,
        ideal,
        relevant,
    } in judged
    {
        // bpref
        // = (1/R) * Σ (1 - min(non-relevant above, R) / min(R, N))   for every relevant result
        // N = judged non-relevant documents in qrels
        if *relevant == 0 {
            continue;
        }

        let non_relevant = ideal.iter().filter(|&&g| g == 0).count();
        let denominator = (*relevant).min(non_relevant);

        let mut above: usize = 0;
        let mut score: f64 = 0.0;
        for grade in ranked {
            match grade {
                Some(g) if *g >= 1 => {
                    if above == 0 || denominator == 0 {
                        score += 1.0;
                    } else {
                        score += 1.0 - above.min(*relevant) as f64 / denominator as f64;
                    }
                }
                Some(_) => above += 1,
                None => {}
            }
        }

        sum += score / *relevant as f64;
    }

    sum / judged.len() as f64
}
