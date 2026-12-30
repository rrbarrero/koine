# Static koined binary on Alpine.
FROM rust:1.96-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p koined

FROM alpine:3.22
COPY --from=build /src/target/release/koined /usr/local/bin/koined
# A fresh named volume copies this ownership.
RUN mkdir /data && chown 65532:65532 /data
USER 65532:65532
# Rebuilding the database needs room for a copy, and /tmp is small.
ENV SQLITE_TMPDIR=/data
ENTRYPOINT ["/usr/local/bin/koined"]
