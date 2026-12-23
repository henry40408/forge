# forge

A collection of small self-hosted web apps. Each app is one binary with one SQLite database.

| App | Purpose |
| --- | --- |
| `feedd` | RSS and Atom reader |

Every app has its own accounts, works without JavaScript, and loads nothing from external sites. The interface is in Traditional Chinese.

## feedd

- Subscribe with a feed or website address, or import an OPML file
- The home page shows up to 30 articles, taking turns between sites, so busy feeds do not crowd out the others
- Feeds are fetched every hour in the background
- Article images go through feedd, so sites do not see your IP address

## Run

You need a recent stable Rust (tested with 1.99) and a C compiler.

```sh
cargo build --release -p feedd
./target/release/feedd
```

1. Open <http://localhost:8080>.
2. Create the first user with the setup code printed in the log. This user is an admin.

## Run with Docker

Images for x86-64 and ARM64 are published with each release. The `main` tag follows the `main` branch and may be unstable.

```sh
docker run -d --name feedd -p 127.0.0.1:8080:8080 -v feedd:/data ghcr.io/henry40408/feedd:latest
docker logs feedd
```

The log shows the setup code. The database is `/data/feedd.sqlite3`. The app runs as user 65532; if you mount a folder instead of a volume, that user must be able to write to it.

To build the image yourself, use `linux/amd64` or `linux/arm64`:

```sh
docker buildx bake --load --set '*.platform=linux/amd64'
```

## Settings

Every setting is an optional environment variable. The Docker image listens on `0.0.0.0:8080` and uses `/data/feedd.sqlite3` instead of the first two defaults.

| Variable | Default | Purpose |
| --- | --- | --- |
| `FEEDD_ADDR` | `127.0.0.1:8080` | Address to listen on |
| `FEEDD_DATABASE` | `feedd.sqlite3` | Path of the database file |
| `FEEDD_TRUSTED_PROXIES` | none | Comma-separated proxy IP addresses; turns on forward auth |

Use HTTPS for any address other than `localhost`; browsers do not keep the login cookie over plain HTTP.

With forward auth on, feedd takes the username from the `Remote-User` header, refuses connections from any other address, and turns off password login. Any program on the proxy's machine can then act as any user. When feedd and the proxy run in Docker, give the proxy container a fixed IP address and do not publish feedd's port.

Back up the database before an upgrade. Migrations only go forward.

## Development

```sh
cargo nextest run --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

- [Principles](docs/PRINCIPLES.md)
- [Design](docs/DESIGN.md)
- [Pipeline](docs/PIPELINE.md)
- [User stories](docs/USER_STORY.md) (Traditional Chinese)

## License

[MIT](LICENSE.txt). Third-party notices: [SecLists](packages/auth/LICENSE-SecLists), [feed-rs](apps/feedd/LICENSE-feed-rs).
