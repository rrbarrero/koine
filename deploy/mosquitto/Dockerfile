# Mosquitto (built from source) with the mosquitto-go-auth plugin, on a
# distroless glibc base (glibc + OpenSSL, no shell). glibc is required: Go
# shared libraries cannot be loaded with dlopen on musl (Alpine), which rules
# out the official Alpine image.
# Sources are pinned by version and SHA-256.

ARG MOSQUITTO_VERSION=2.1.4
ARG MOSQUITTO_SHA256=ca30b26ccd3041c0e11fc407fe4f2e62bc445e8d8dea94a083cc60c09bd5ea30
ARG GOAUTH_VERSION=3.0.0
ARG GOAUTH_SHA256=2ec2b676afd78c817a90574e08b8ba2425f71b8bc8959a1782545e827f2a7323

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS mosquitto
ARG MOSQUITTO_VERSION
ARG MOSQUITTO_SHA256
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential cmake ca-certificates curl \
        libssl-dev libcjson-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /build
RUN curl -fsSL -o mosquitto.tgz "https://mosquitto.org/files/source/mosquitto-${MOSQUITTO_VERSION}.tar.gz" \
 && echo "${MOSQUITTO_SHA256}  mosquitto.tgz" | sha256sum -c - \
 && tar xzf mosquitto.tgz
# Broker only: no clients, apps, bundled plugins, docs or tests.
RUN cmake -S mosquitto-${MOSQUITTO_VERSION} -B out \
        -DCMAKE_BUILD_TYPE=Release \
        -DWITH_DOCS=OFF -DWITH_TESTS=OFF -DWITH_APPS=OFF -DWITH_CLIENTS=OFF \
        -DWITH_PLUGINS=OFF -DWITH_LIB_CPP=OFF -DWITH_CTRL_SHELL=OFF -DWITH_SOCKS=OFF \
 && cmake --build out --parallel "$(nproc)" \
 && strip out/src/mosquitto

FROM golang:1.24-bookworm@sha256:1a6d4452c65dea36aac2e2d606b01b4a029ec90cc1ae53890540ce6173ea77ac AS goauth
ARG MOSQUITTO_VERSION
ARG GOAUTH_VERSION
ARG GOAUTH_SHA256
RUN apt-get update && apt-get install -y --no-install-recommends libcjson-dev \
 && rm -rf /var/lib/apt/lists/*
COPY --from=mosquitto /build/mosquitto-${MOSQUITTO_VERSION}/include /mosquitto-include
WORKDIR /build
RUN curl -fsSL -o goauth.tgz "https://github.com/iegomez/mosquitto-go-auth/archive/refs/tags/${GOAUTH_VERSION}.tar.gz" \
 && echo "${GOAUTH_SHA256}  goauth.tgz" | sha256sum -c - \
 && tar xzf goauth.tgz
WORKDIR /build/mosquitto-go-auth-${GOAUTH_VERSION}
# Same two steps as the upstream Makefile: the c-archive build generates
# go-auth.h, which the C part of the c-shared build includes.
ENV CGO_CFLAGS="-I/mosquitto-include -fPIC"
RUN go build -buildvcs=false -buildmode=c-archive go-auth.go \
 && CGO_LDFLAGS="-shared" go build -buildvcs=false -ldflags="-s -w" -buildmode=c-shared -o /build/go-auth.so

# Runtime files gathered here: libcjson (not in distroless) and the data
# directory owned by the mosquitto user.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS rootfs
RUN apt-get update && apt-get install -y --no-install-recommends libcjson1 \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /out/lib /out/mosquitto/data \
 && cp -L /usr/lib/*-linux-gnu/libcjson.so.1 /out/lib/

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=rootfs /out/lib/libcjson.so.1 /usr/lib/libcjson.so.1
COPY --from=rootfs --chown=1883:1883 /out/mosquitto/data /mosquitto/data
COPY --from=mosquitto /build/out/src/mosquitto /usr/sbin/mosquitto
COPY --from=goauth /build/go-auth.so /mosquitto/go-auth.so
COPY mosquitto.conf /mosquitto/config/mosquitto.conf
USER 1883:1883
EXPOSE 1883
ENTRYPOINT ["/usr/sbin/mosquitto"]
CMD ["-c", "/mosquitto/config/mosquitto.conf"]
