FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
ENV PATH=/root/.cargo/bin:/root/.local/bin:$PATH
ENV PIP_BREAK_SYSTEM_PACKAGES=1

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bash \
        build-essential \
        ca-certificates \
        curl \
        git \
        gnupg \
        libegl1-mesa-dev \
        libgl1-mesa-dev \
        libssl-dev \
        libwayland-dev \
        libxcb1-dev \
        libxi-dev \
        libxkbcommon-dev \
        libxrandr-dev \
        pkg-config \
        python3 \
        python3-pip \
    && mkdir -p /etc/apt/keyrings \
    && curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
        -o /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
        > /etc/apt/sources.list.d/github-cli.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends gh \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable

WORKDIR /opt/rpe-bootstrap
COPY scripts/ci/tool-versions.env scripts/ci/tool-versions.env
COPY scripts/ci/bootstrap-tools.sh scripts/ci/bootstrap-tools.sh
RUN sed -i 's/\r$//' scripts/ci/tool-versions.env scripts/ci/bootstrap-tools.sh \
    && bash scripts/ci/bootstrap-tools.sh \
    && cargo llvm-cov --version \
    && cargo deny --version \
    && python3 - <<'PY'
import importlib.metadata
print(importlib.metadata.version("diff-cover"))
PY

WORKDIR /work
CMD ["bash"]
