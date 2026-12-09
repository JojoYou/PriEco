# syntax=docker/dockerfile:1
FROM docker.io/library/rust:1.100-bookworm AS builder

# Dependencies
RUN apt-get update && apt-get install -y --no-install-recommends \
    clang llvm libclang-dev cmake \
    libssl-dev libzstd-dev \
    libsnappy-dev liblz4-dev \
    python3 git \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

ARG FEATURES=cuda
ENV CUDARC_CUDA_VERSION=11080

RUN --mount=type=bind,target=/build,rw \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target \
    cargo build --release -p prieco_rs --features ${FEATURES} \
    && mkdir -p /out \
    && cp target/release/prieco_rs /out/

# Runtime
FROM docker.io/nvidia/cuda:11.8.0-cudnn8-runtime-ubuntu22.04 AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates libssl3 libzstd1 libstdc++6 \
    && rm -rf /var/lib/apt/lists/*

RUN useradd -m -u 1001 prieco

WORKDIR /app

COPY runtime/libs/ /usr/local/lib/
RUN for l in nvrtc cublas cublasLt; do \
      f=$(ls /usr/local/cuda/lib64/lib$l.so.* 2>/dev/null | head -1); \
      [ -n "$f" ] && ln -sf "$f" /usr/local/lib/lib$l.so; \
    done; \
    test -e /usr/local/lib/libnvrtc.so && ldconfig

ENV ORT_STRATEGY=system
ENV ORT_DYLIB_PATH=/usr/local/lib/libonnxruntime.so

COPY --chown=prieco:prieco --from=builder /out/prieco_rs ./prieco_rs
COPY --chown=prieco:prieco backend/data/ ./backend/data/
COPY --chown=prieco:prieco frontend/ ./frontend/
COPY --chown=prieco:prieco container/entrypoint.sh ./entrypoint.sh

RUN chmod +x entrypoint.sh \
    && mkdir -p runtime/config frontend/site \
    && chown -R prieco:prieco runtime frontend/site \
    && chown prieco:prieco /app

VOLUME ["/app/runtime"]

USER prieco
ENTRYPOINT ["/app/entrypoint.sh"]
