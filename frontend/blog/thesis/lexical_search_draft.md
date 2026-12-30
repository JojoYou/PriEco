---
title: 
date: 2026-12-29
desc: Improving lexical search
image: 
---

## Purpose

### Question

Does Czech word normalization improve passage retrieval in semANT? And which way of applying it works best? Query expansion or a separately indexed field or both?

### Hypothesis

The right combination of query expansion and separately indexed fields gives the best results.

#### [PriEco](https://prieco.net/)

I've tested techniques used in this compared in this [issue](https://github.com/DCGM/semant-demo/issues/426) and here is how it ended up:
PriEco doesn't have Czech benchmark yet, but:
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
- semANT: a setting of the `Chunks` collection. It now uses only Weaviate's English list, so Czech function words count in BM25 (#1029).

### How the techniques combine

The groups are independent choices, so a variant is one choice per group:

- **Morphology:** none / light stem / aggressive stem / lemma
- **Folding:** keep diacritics / fold
- **Stopwords:** none / Czech list

**Order matters:** morphology first, then folding. The stemmer's rules and simplemma's dictionary both need the diacritics (`-ých`, `Praze`). Folding first would break them.

The morphology × folding grid (8 cells):

| | keep diacritics | fold |
|---|---|---|
| **no morphology** | `none` (baseline) | `fold` |
| **light stem** | `stem` | `stem+fold` |
| **aggressive stem** | `stem-aggressive` | `stem-aggressive+fold` |
| **lemma** | `simplemma` | `simplemma+fold` |

Each cell can be applied in three ways:
- **Indexed field:** `text_<variant>` alone, or weighted together with `text`.
- **Query expansion:** index unchanged. The query keeps its words and gets at most N corpus forms with the same key.
- **Both.**

A full grid (8 × 2 stopwords × 3 applications × 2 weightings, in BM25 and hybrid) would be hundreds of runs. So the runs go in stages, each building on the winner of the one before:

| Stage | What varies | Runs |
|---|---|---|
| 1 | the 8 cells, as indexed fields, BM25 | 8 |
| 2 | the best 2–3 × field / expansion / both, field alone vs weighted with `text` | about 12 |
| 3 | stopwords on the winner | 2 |
| 4 | the finalists in hybrid at α = 0.75 | 3–4 |

**Evaluation slices:** all queries, Czech queries × Czech sources (primary), the other language pairs (regressions only), and **Czech queries with the diacritics removed**. The dataset has no such query style, and that is the case folding is for. The stripped queries keep their grades, so no new judging is needed.

Further rules:
- The canonical `text` is never changed. In hybrid search only the BM25 part is rewritten, and the query embedding uses the original query.
- Czech only (#880's scope). The chunk's and the query's `language` decide. Other languages pass through unchanged.

### Plan

- [x] Pipeline check: BM25 baseline on the synthetic fixture
- [x] Choose the normalizers: the seven variants above (word-level comparison below)
- [ ] `morphology.py`: tokenizer, the normalizers, an expansion index from the corpus, query expansion, with unit tests
- [ ] A query-rewrite option per run configuration; existing configuration ids unchanged
- [ ] Experiment-only `text_<variant>` properties in the benchmark store; the `default` BM25 set must not silently include them
- [ ] A small Czech fixture: inflection, ambiguity, exact names, quoted queries, OCR noise, missing diacritics, old spelling
- [ ] Runs on the real dataset: BM25 and hybrid, latency, index size, preprocessing throughput
- [ ] Method in `docs/SEARCH_BENCHMARK.md`; report and recommendation in `docs/archive/reports-2026/` and on #880 (the `fold` results also on #511)

## Changes

- `semant_demo/configs/search_benchmark/czech_morphology_880.fixture.yaml`: the baseline experiment on the synthetic fixture (BM25, the application's default properties and `text` only). The config is synthetic, so it is in Git; datasets, runs and reports stay outside it.
- No application, API, schema or generated-client change. No documentation impact yet.

### Reproduce the baseline

```sh
cd semant_demo_backend
python -m tests.search_benchmark_fixture ~/semant-search-benchmark/datasets/fixture
CONFIG=semant_demo/configs/search_benchmark/czech_morphology_880.fixture.yaml
python -m semant_demo.benchmarks.search_relevance.runner run --config $CONFIG --run-id 880-fixture-baseline
python -m semant_demo.benchmarks.search_relevance.report report \
  --dataset ~/semant-search-benchmark/datasets/fixture/dataset \
  --run ~/semant-search-benchmark/runs/880-fixture-baseline \
  --out ~/semant-search-benchmark/reports/880-fixture-baseline
```

Result with this config (commit `c629e5b4`; 18 searches, 0 failed). This checks the pipeline only: nine synthetic chunks say nothing about quality. Both rows are equal because the fixture has text only in `text`.

| Configuration | nDCG@10 | Recall@50 | Hit@10 (source) |
|---|---|---|---|
| BM25, application default | 0.514 | 0.481 | 0.556 |
| BM25, `text` only | 0.514 | 0.481 | 0.556 |


### Word-level comparison of the normalizers

A quick look at single words, not a search measurement (script outside the repository). Selected rows:

| Word | fold | stem | simplemma | hunspell |
|---|---|---|---|---|
| stodoly / stodolách | stodoly / stodolach | stodol / stodol | stodola / stodola | stodola / stodola |
| obce / obcí | obce / obci | obk / obk | obec / obec | obec / obec |
| vyhořela / vyhořelo | vyhorela / vyhorelo | vyhořl / vyhořl | vyhořet / **vyhořelo** | vyhořet / vyhořet |
| byl / je / jsou | unchanged | byl / je / jso | být / být / být | unchanged |
| Brně / Praze / Prahy | brne / praze / prahy | brn / prah / prah | Brno / Praha / Praha | Brno / Praha / **Prah** |
| Nováka / Nováková | novaka / novakova | novák / novák | Novák / Nováková | Novák / Nováková |
| ženu (žena or hnát) | zenu | žn | žena | ženu |
| sedlaka / Novakovi (no diacritics) | sedlaka / novakovi | sedlak / novak | **unchanged** | **sedlaka** / Novak |
| st0dola / sedlák8 (OCR errors) | unchanged | st0dol / sedlák8 | unchanged | unchanged |
| Wídeň / giménasium (old spelling) | widen / gimenasium | wídň / giménasium | unchanged | unchanged |

Observations:
- **`stem`** maps the forms of a word to one key most consistently, including some input without diacritics, but over-merges: `Praha` and `práh` (threshold) both become `prah`, and female surnames merge with male ones.
- **`simplemma`** gives correct lemmas for standard Czech, but leaves words written without diacritics unchanged (the dictionary has no such forms) and misses some forms (`vyhořelo`).
- **`+fold` after lemmatization** makes the result insensitive to diacritics, but cannot help a lemmatizer that does not recognize the undiacritized input word.
- **`hunspell`** is close to simplemma, leaves irregular verbs unchanged, makes some errors (`Prahy` → `Prah`), and is very slow in pure Python: about 370 words/s, against more than 700,000 words/s for the others. A 10k-chunk corpus would take over an hour; a native Hunspell binding would be needed for a larger one.
- **No variant handles OCR errors or historical spelling.** These remain for other techniques (#426).

## Checks run

- The runner's dry run and a full run of the committed config against a benchmark-owned Weaviate 1.40.1 (Podman): 18/18 searches, the numbers above.
- `report report` on that run.
- `make check-docs`: 0 broken links.

## Checks not run

- `make check` and the benchmark's tests: no code has changed yet.
- Hybrid configurations: no embedding endpoint yet (see open decisions).

## Risks and open decisions

- **Dataset (needed for results):** where are `v1-preview3` (PR #883) and its runs, and may this pilot use them? Its Czech part is about 10k chunks, the size #880 asks for. Its existing hybrid runs could serve as the hybrid baseline.
- **Embedding endpoint** for hybrid runs, if they cannot be reused.
- **Licenses for a possible deployment:** the tested variants are MIT, Apache-2.0 or a GPL dictionary (`hunspell`). The GPL dictionary would need a check before any production use; experiment use is not production approval.
- **Czech stopwords (draft proposal from #1029 / PR #1033):** `Chunks` uses only Weaviate's `en` stopword preset, so Czech function words count as BM25 terms. Measuring a Czech stopword list here as one more variant would be cheap, and the draft asks for it to be measured in #712 first. Should it be in this pilot's scope?
- A lemma field must not change the `default` BM25 property set silently: the comparisons use explicit property sets.

## Development friction

- **Podman:** the benchmark store's automatic container start checks `docker info --format {{.ServerVersion}}`. Podman has no such field, so it fails even behind a `docker` → `podman` wrapper. Workaround: start the container by hand with the arguments of `container.py:run_arguments` and set `store.host` and the ports. Possible fix: accept Podman's `{{.Version.Version}}`, or treat a failed version template as "daemon reachable" when `docker info` itself succeeds.
- **Branch upstream:** `git switch -c BRANCH origin/main` sets `origin/main` as the upstream, so the first `git push` offers `HEAD:main`. Using `git push -u origin HEAD` avoids it.