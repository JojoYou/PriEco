# Build
FROM docker.io/library/rust:1.100-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    clang llvm libclang-dev cmake libssl-dev libzstd-dev libsnappy-dev liblz4-dev python3 git \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build
ENV CUDARC_CUDA_VERSION=11080
ARG PROFILE=release
ARG BUILD_ID

RUN --mount=type=bind,target=/build,rw \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --profile $PROFILE -p prieco_rs --features cuda \
    && cp target/$PROFILE/prieco_rs /usr/local/bin/

# Run
FROM docker.io/nvidia/cuda:11.8.0-cudnn8-runtime-ubuntu22.04

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 libzstd1 \
    && rm -rf /var/lib/apt/lists/*

COPY runtime/libs/ /usr/local/lib/
RUN for l in nvrtc cublas cublasLt; do \
      ln -sf "$(ls /usr/local/cuda/lib64/lib$l.so.* | head -1)" /usr/local/lib/lib$l.so; \
    done && ldconfig
ENV ORT_DYLIB_PATH=/usr/local/lib/libonnxruntime.so

WORKDIR /app
COPY --from=builder /usr/local/bin/prieco_rs ./prieco_rs
COPY backend/data/ ./backend/data/
COPY frontend/ ./frontend/
RUN mkdir -p frontend/site

USER 1001
ENTRYPOINT ["./prieco_rs"]
