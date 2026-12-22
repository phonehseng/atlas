# atlas for a nas: built in one container, run in another that holds nothing but the program
# build it from the top folder of the repository, because it shares code with the windows version
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /atlas/server
COPY native/src ../native/src
COPY server/Cargo.toml server/Cargo.lock ./
COPY server/src src
COPY server/web web
RUN cargo test --release --locked && cargo build --release --locked

FROM scratch
COPY --from=build /atlas/server/target/release/atlas-server /atlas-server
USER 1000:1000
EXPOSE 8700
ENTRYPOINT ["/atlas-server"]
