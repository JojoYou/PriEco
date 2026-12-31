---
title: Improving lexical search for Czech in semANT
date: 2026-12-30
desc: Does folding, stemming or lemmatization help find Czech historical texts?
image:
---

## Purpose

### Question

Does Czech word normalization improve passage retrieval in semANT? And which way of applying it works best? Query expansion or a separately indexed field or both?

### Hypothesis

The right combination of query expansion and separately indexed fields gives the best results.

#### [PriEco](https://prieco.net/)

I tested the techniques from this [issue](https://github.com/DCGM/semant-demo/issues/426) in PriEco first. PriEco doesn't have Czech benchmark yet, but:
| Language/nDCG@10 |  No stemming | Stemming | Change |
|---|---|---|---|
| Finnish (MIRACL) | 0.5808 | 0.6030 | +0.022 |
| Indonesian (MIRACL) | 0.4777 | 0.4768 | −0.001 |
| **Average** | 0.52925| 0.5399| **+0.01065** |

| Set/nDCG@10 | Start | Now | Change |
|---|---|---|---|
| MIRACL Finnish | 0.5808 | 0.6248 | +0.044 |
| MIRACL Indonesian | 0.4777 | 0.4949 | +0.017 |
| BEIR SciFact | 0.5652 | 0.5779 | +0.013 |
| BEIR NFCorpus | 0.2876 | 0.2955 | +0.008 |

Live queries improved much more than these numbers show:

| Query | Before | Now |
|---|---|---|
| `Attention Is All You Need` | Songs, a manga, a shop named "All You Need" | Pages about the paper first |
| `capital of Kazakhstan` | Travel agencies, cheap calls | A page answering Astana first |
| `tokio spawn_blocking vs block_in_place difference` | Gambling spam | The official `tokio::task::spawn_blocking` docs first |

### Techniques

#### Separately indexed fields

##### Folding
Removes diacritics, so words typed with and without them match.
- Example: `žena` → `zena`, but also `být` = `byt`
- semANT: Weaviate ≥ 1.37 can fold inside the index (`textAnalyzer.asciiFold`), with no Python code. Also evidence for #511.

##### Stemming
Cuts word endings by fixed rules, without a dictionary. The result is a key, not a real word. Fast and works on unknown words, but can merge different words. A **light** stemmer cuts case endings only, an **aggressive** one also derivations.
- Example: `stodolách` → `stodol`, `Nováková` = `Novák`, aggressive also `ženský` → `žen`
- semANT: our own Python port of Lucene's Czech stemmer (Apache-2.0), run at ingestion for a field and on the query. Weaviate has no Czech stemmer.

##### Lemmatization
Looks up a word's dictionary base form. The result is a real word, so it is precise, but a word missing from the dictionary stays unchanged, including words written without diacritics.
- Example: `stodolách` → `stodola`, `byl` → `být`, but `sedlaka` stays `sedlaka`
- semANT: `simplemma` (MIT, Python, no model download), run at ingestion for a field and on the query. Context-aware lemmatizers (MorphoDiTa, UDPipe) are not tested because their Czech models are non-commercial.

#### Query expansion
Adds extra terms to the query, so it also matches texts that use other forms or words. The index stays as it is, so expansion can be tuned or switched off at any time, but every added term can bring false matches.
- Example: `stodola` → `stodola stodoly stodolách stodolu`
- semANT: the backend would rewrite only the BM25 part of the query, and the embedding keeps the original query. #880 tests only expansion by word forms.

##### Stopwords
Drops frequent function words that carry no meaning for search.
- Example: `a`, `se`, `je`, `na`
- semANT: a setting of the `Chunks` collection. It now uses only Weaviate's English list, so Czech function words count in BM25. A follow-up issue is proposed (see Issues).

### Metrics

- **nDCG@10** is the main metric.
- **Recall@50** shows whether new passages get into the candidates.
- **unjudged@10** shows how many of the top 10 results have no relevance grade yet.
- **Morphology** finds passages the old search missed, and these are ungraded, so standard nDCG@10 counts them as not relevant. The condensed nDCG@10 leaves them out, so the two together show whether a drop is real or only missing grades.

### Plan

#### 1. Benchmark
- [x] Dataset generator, isolated runner and reports (#726, #727, #728, merged in #883)
- [x] Preview dataset `v1-preview3`: 630 queries in Czech, German and English
- [ ] More metrics([#1067](https://github.com/DCGM/semant-demo/issues/1067)): Success@1, MRR@10, MAP@20, R-Prec, bpref and Success@10 (any relevant result)
- [ ] Cost ([#1068](https://github.com/DCGM/semant-demo/issues/1068)): latency p50/p95, index size and preprocessing time for every variant
- [ ] Query slice without diacritics ([#1069](https://github.com/DCGM/semant-demo/issues/1069))
- [ ] Frozen dataset `v1` (#730), for the final comparison

#### 2. Baseline
- [ ] BM25 on `text` and on the application default
- [ ] Hybrid with α = 0.75 (#1042)
- [ ] All metrics, overall, Czech → Czech and per query style

#### 3. Techniques, each as a separately indexed field
- [ ] Folding (Weaviate `asciiFold`)
- [ ] Stemming (light Czech stemmer)
- [ ] Stemming + folding
- [ ] Lemmatization (`simplemma`)
- [ ] Lemmatization + folding
- [ ] Each field alone and weighted with `text`, to find the best weight

#### 4. Query expansion
- [ ] Expansion by word forms for the two best techniques from step 3
- [ ] Expansion cap and the user's own word weighted above the added forms
- [ ] Quoted and exact queries stay unexpanded

#### 5. Combinations
- [ ] Best field + best expansion together
- [ ] Each winner also in hybrid search, because embeddings may already cover part of the gain
- [ ] Stopwords: Czech list vs the current English list, on the best combination

#### 6. Grade new passages
- [ ] Judge the passages the new variants found that nobody graded yet (LLM judge, needs approval because it's a paid call)
- [ ] Rerun the affected variants

#### 7. Results
- [ ] #880 answer: expansion, field, both or neither, with numbers and false-match examples
- [ ] Confirm the winners on `v1` (#730)
- [ ] Re-tune hybrid α with the new BM25

#### 8. Follow-ups
- [ ] Open each follow-up issue once its scope is clear (see Issues)
- [ ] Deployment issue, only if something is worth adopting

## Issues

### Existing
- [#426](https://github.com/DCGM/semant-demo/issues/426) Improved lexical search: this parent issue
- [#880](https://github.com/DCGM/semant-demo/issues/880) Czech morphology: query expansion vs indexed lemmas. Steps 3–7 of the plan
- [#712](https://github.com/DCGM/semant-demo/issues/712) Search relevance benchmark: dataset, runner and reports
- [#730](https://github.com/DCGM/semant-demo/issues/730) Frozen benchmark dataset `v1` in Czech, English and German
- [#511](https://github.com/DCGM/semant-demo/issues/511) Diacritic-insensitive title filter. Related to folding, but only for titles
- [#1042](https://github.com/DCGM/semant-demo/pull/1042) Hybrid α = 0.75, the hybrid baseline (merged)
- [#128](https://github.com/DCGM/semant-demo/issues/128), [#560](https://github.com/DCGM/semant-demo/issues/560), [#87](https://github.com/DCGM/semant-demo/issues/87) Schema, ingestion and backfill, needed only for deployment

### Proposed
- Czech stopwords in BM25: Czech function words now count as terms
- Folding in passage search: queries typed without diacritics
- OCR errors and historical spelling: character n-grams, spelling variants
- German morphology: stemming, lemmas and compounds for German
- Synonyms: blocked until a Czech synonym source with a usable license exists

### Will be proposed
- More benchmark metrics (under #712): Success@1, MRR@10, MAP@20, R-Prec, bpref
- Deployment of the chosen normalization: only if #880 recommends one

## Reproduce the baseline
```sh
cd semant_demo_backend
CONFIG=semant_demo/configs/search_benchmark/czech_morphology_880.v1-preview3.yaml
python -m semant_demo.benchmarks.search_relevance.runner run --config $CONFIG --run-id 426-v1-preview3-baseline
python -m semant_demo.benchmarks.search_relevance.report report \
  --dataset ~/semant-search-benchmark/datasets/v1-preview3 \
  --run ~/semant-search-benchmark/runs/426-v1-preview3-baseline \
  --out ~/semant-search-benchmark/reports/426-v1-preview3-baseline
```

`v1-preview3` has 630 queries in Czech, German and English. The dataset, runs and reports stay outside Git.

| Configuration | Slice | nDCG@10 | nDCG@10 condensed | Recall@50 | unjudged@10 |
|---|---|---|---|---|---|
| BM25, application default | all | | | | |
| BM25, `text` only | all | | | | |
| BM25, `text` only | Czech → Czech | | | | |