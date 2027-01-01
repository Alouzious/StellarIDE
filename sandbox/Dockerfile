FROM rust:1.100.1

ENV PATH="/usr/local/cargo/bin:${PATH}" \
    RUSTUP_TOOLCHAIN=stable

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    pkg-config \
    libssl-dev \
    curl \
    git \
    nano \
    vim \
    less \
    grep \
    findutils \
    procps \
    && rm -rf /var/lib/apt/lists/*

# wasm32 target
RUN rustup target add wasm32-unknown-unknown

# Download pre-built stellar CLI binary instead of compiling from source
RUN curl -L https://github.com/stellar/stellar-cli/releases/download/v22.6.0/stellar-cli-22.6.0-x86_64-unknown-linux-gnu.tar.gz \
    | tar -xz -C /usr/local/bin \
    && chmod +x /usr/local/bin/stellar \
    && ln -sf /usr/local/bin/stellar /usr/local/bin/soroban

# Scout's installer otherwise selects a dylint-link release that requires a newer Rust nightly.
RUN curl -fLsS https://static.crates.io/crates/cargo-scout-audit/cargo-scout-audit-0.3.16.crate \
    -o /tmp/cargo-scout-audit-0.3.16.crate \
    && echo "0239555bd6f4755d25b849b94613d1c126d84eb481f9b6223f21d54e8eb39a82  /tmp/cargo-scout-audit-0.3.16.crate" | sha256sum -c - \
    && mkdir -p /tmp/cargo-scout-audit \
    && tar -xzf /tmp/cargo-scout-audit-0.3.16.crate -C /tmp/cargo-scout-audit --strip-components=1 \
    && sed -i '/\.arg("dylint-link")/i\        .arg("--locked")\n        .arg("--version")\n        .arg("6.7.0")' /tmp/cargo-scout-audit/build.rs \
    && cargo install --locked --path /tmp/cargo-scout-audit \
    && rm -rf /tmp/cargo-scout-audit /tmp/cargo-scout-audit-0.3.16.crate

WORKDIR /workspace
