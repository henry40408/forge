# forge

A collection of small self-hosted web apps. Each app is one binary with one SQLite database.

| App | Purpose |
| --- | --- |
| `feedd` | RSS and Atom reader |
| `hushd` | DNS server that blocks ads and trackers |
| `pingd` | Watches scheduled jobs and tells you when one fails or does not run |

Every app has its own accounts, works without JavaScript, and loads nothing from external sites.

## Run

Pick an app below and start it with Docker or from source. Then:

1. Open <http://localhost:8080>.
2. Create the first user with the setup code printed in the log. This user is an admin.

Every app uses port 8080 by default; give each its own port to run several on one machine.

### With Docker

Images for x86-64 and ARM64 are published with each release. The `main` tag follows the `main` branch and may be unstable.

The database is in `/data`. The apps run as user 65532; if you mount a folder instead of a volume, that user must be able to write to it.

To build the images yourself, use `linux/amd64` or `linux/arm64`:

```sh
docker buildx bake --load --set '*.platform=linux/amd64'
```

### From source

You need a recent stable Rust (tested with 1.99) and a C compiler.

```sh
cargo build --release
```

The programs are `feedd`, `hushd` and `pingd` in `target/release`.

### HTTPS and forward auth

Use HTTPS for any address other than `localhost`; browsers do not keep the login cookie over plain HTTP.

Set `FEEDD_TRUSTED_PROXIES`, `HUSHD_TRUSTED_PROXIES` or `PINGD_TRUSTED_PROXIES` to turn on forward auth. The app then takes the username from the `Remote-User` header, refuses connections from any other address, and turns off password login. Any program on the proxy's machine can then act as any user. When the app and the proxy run in Docker, give the proxy container a fixed IP address and do not publish the app's web port.

### Upgrade

Back up the database before an upgrade. Migrations only go forward.

## feedd

- Subscribe with a feed or website address, or import an OPML file
- The home page shows up to 30 articles, taking turns between sites, so busy feeds do not crowd out the others
- Feeds are fetched every hour in the background
- Article images go through feedd, so sites do not see your IP address

### Start feedd

```sh
docker run -d --name feedd -p 127.0.0.1:8080:8080 -v feedd:/data ghcr.io/henry40408/feedd:latest
docker logs feedd
```

### feedd settings

Every setting is an optional environment variable.

| Variable | Default | In Docker | Purpose |
| --- | --- | --- | --- |
| `FEEDD_ADDR` | `127.0.0.1:8080` | `0.0.0.0:8080` | Address to listen on |
| `FEEDD_DATABASE` | `feedd.sqlite3` | `/data/feedd.sqlite3` | Path of the database file |
| `FEEDD_TRUSTED_PROXIES` | none | none | Comma-separated proxy IP addresses; turns on forward auth |

## hushd

- Answers DNS over UDP and TCP on the local network, and DNS over HTTPS for registered devices, also away from home
- Blocks domains with blocklists and your own block and allow entries
- Asks Cloudflare, then Quad9, over HTTPS; you can change them
- Shows queries of the last 7 days, at most 1,000,000

### Start hushd

Publish port 53 on the server's LAN address (here `192.168.1.2`), so that the logs show the real client addresses on Linux and a local resolver can keep `127.0.0.53`:

```sh
docker run -d --name hushd -p 127.0.0.1:8080:8080 -p 192.168.1.2:53:53/udp -p 192.168.1.2:53:53/tcp -v hushd:/data ghcr.io/henry40408/hushd:latest
docker logs hushd
```

Publish the ports as above rather than use host networking: there user 65532 cannot bind port 53.

From source, DNS listens on `127.0.0.1:5300`; set `HUSHD_DNS_ADDR` to serve other machines.

### hushd settings

Every setting is an optional environment variable.

| Variable | Default | In Docker | Purpose |
| --- | --- | --- | --- |
| `HUSHD_ADDR` | `127.0.0.1:8080` | `0.0.0.0:8080` | Address of the web pages and DNS over HTTPS |
| `HUSHD_DATABASE` | `hushd.sqlite3` | `/data/hushd.sqlite3` | Path of the database file |
| `HUSHD_DNS_ADDR` | `127.0.0.1:5300` | `0.0.0.0:53` | Comma-separated addresses for DNS over UDP and TCP |
| `HUSHD_TRUSTED_PROXIES` | none | none | Comma-separated proxy IP addresses; turns on forward auth |

### hushd on your network

- Do not make port 53 reachable from the internet. hushd ignores public addresses, but Docker's proxy can make them look private
- `[::]:53` serves IPv4 and IPv6. If one interface has several addresses, name the one that devices ask
- A registered device needs HTTPS and a host name that also works from inside your network
- Behind a proxy, exclude `/dns-query/` from the proxy's login and access log, then test a device's address once
- Devices keep old answers until their TTL ends, also after you change a rule
- Devices and browsers that use their own encrypted DNS are not blocked
- Quad9 refuses queries from France; Cloudflare comes first
- A board without a clock battery needs a plain DNS upstream in last place, or HTTPS upstreams can fail after a power cut
- The server itself can use hushd as its DNS if at least one upstream has an IP address

## pingd

- Gives each scheduled job a private address; the job reports there with `curl` when it starts, finishes or fails
- Expects jobs at a fixed interval or by a cron schedule with a time zone
- Notifies through ntfy and Pushover, once when a job is overdue or fails and once when it recovers
- Keeps the last 100 reports of each job with the last 10 KB of their logs

### Start pingd

```sh
docker run -d --name pingd -p 127.0.0.1:8080:8080 -v pingd:/data ghcr.io/henry40408/pingd:latest
docker logs pingd
```

Then, as admin, open "Notifications" and set the external address, ntfy, or Pushover.

### pingd settings

Every setting is an optional environment variable.

| Variable | Default | In Docker | Purpose |
| --- | --- | --- | --- |
| `PINGD_ADDR` | `127.0.0.1:8080` | `0.0.0.0:8080` | Address to listen on |
| `PINGD_DATABASE` | `pingd.sqlite3` | `/data/pingd.sqlite3` | Path of the database file |
| `PINGD_TRUSTED_PROXIES` | none | none | Comma-separated proxy IP addresses; turns on forward auth |

### Jobs that report to pingd

- Behind a proxy, exclude `/ping/` from the proxy's login and access log, then report once to test it
- Anyone who knows a report address can report; renew it if it leaks
- pingd does not watch itself: while it is stopped it receives no reports and sends nothing
- An ntfy server needs a public certificate or plain HTTP
- All users share one Pushover application and its monthly quota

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
