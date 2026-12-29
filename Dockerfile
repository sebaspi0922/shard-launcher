# Servidor MCP de Shard (`shard mcp`, stdio) para Glama y clientes MCP con Docker.
# Usa el binario de la release en vez de compilar: la imagen pesa poco y se
# construye en segundos.
#
#   docker build -t shard-mcp .
#   docker run -i --rm -v shard-data:/data shard-mcp

FROM debian:bookworm-slim AS download
ARG SHARD_VERSION=0.2.1
# SHA256 del tar.gz de Linux, el mismo que publica SHA256SUMS.txt de la release.
ARG SHARD_SHA256=480c31f87ee461a69014b7b8b3511d3e8b74c6ba998df9f7a1fa7b99349e6d9b
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /tmp/shard
RUN set -eu; \
    base="https://github.com/sebaspi0922/shard-launcher/releases/download/v${SHARD_VERSION}"; \
    tarball="Shard-${SHARD_VERSION}-linux-x86_64.tar.gz"; \
    curl -fsSLO "${base}/${tarball}"; \
    curl -fsSLO "${base}/SHA256SUMS.txt"; \
    grep " ${tarball}\$" SHA256SUMS.txt | sha256sum -c -; \
    echo "${SHARD_SHA256}  ${tarball}" | sha256sum -c -; \
    tar -xzf "${tarball}" --strip-components=1 "Shard-${SHARD_VERSION}-linux-x86_64/shard"

FROM debian:bookworm-slim
# El binario solo enlaza glibc y libgcc; ca-certificates hace falta para Modrinth.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 10001 shard \
 && mkdir /data && chown shard:shard /data
COPY --from=download /tmp/shard/shard /usr/local/bin/shard
USER shard
VOLUME ["/data"]
ENTRYPOINT ["shard", "--data-dir", "/data", "mcp"]
