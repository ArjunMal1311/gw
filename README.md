# gw

A local gateway that pools API keys for any service (Gemini, OpenAI and compatible APIs,
ElevenLabs, Apify, or your own service file). Point a vendor's own SDK at
`http://127.0.0.1:8080/<service>` instead of the vendor. gw picks a free key, rests keys
that hit limits or fail, and passes the vendor's answer back untouched.

## Use it

```bash
cargo build --release              # the binary is target/release/gw
docker run -d --name gw-redis -p 127.0.0.1:6379:6379 redis:7-alpine   # or skip it: GW_STORE=memory
gw service add gemini              # also: openai, elevenlabs, apify (see `gw service templates`)
gw keys add gemini                 # hidden prompt, or pipe in one key per line
gw serve                           # Redis on 127.0.0.1:6379; or GW_STORE=memory
```

Then, in your code, change only the base URL (the SDK's own key can be any dummy):

```python
client = genai.Client(api_key="dummy",
    http_options=types.HttpOptions(base_url="http://127.0.0.1:8080/gemini"))
```

What is it doing?

```bash
gw status                          # every key: ready or resting, why, used today
gw why gemini 1a2b                 # one key (last 4 characters or id): state + history
gw logs -n 50 --service gemini     # recent calls
```

Try everything without real keys: `scripts/smoke.sh` (a fake vendor, a throwaway config, real
SDK and curl calls through the real binary).

## Jobs that span several calls (Apify)

Some APIs start a job with one call and read it with later ones: an Apify run is started,
polled and its dataset downloaded, and only the key that started it can read it. gw names the
key it used in the `x-gw-key-id` response header; send the same header on the follow-up calls
and gw uses that key again, even if it is resting (an unknown id is a 400).

```bash
curl -si -X POST http://127.0.0.1:8080/apify/v2/acts/apify~instagram-profile-scraper/runs \
     -H 'Authorization: Bearer dummy' -H 'Content-Type: application/json' -d '{"usernames":["nasa"]}' \
  | grep -i x-gw-key-id                       # x-gw-key-id: 9c56cc51b374c3ba
curl -s http://127.0.0.1:8080/apify/v2/actor-runs/<run-id> -H 'x-gw-key-id: 9c56cc51b374c3ba'
```

## Settings (environment variables)

| Variable | Default | Meaning |
|---|---|---|
| `GW_HOST`, `GW_PORT` | `127.0.0.1`, `8080` | where to listen (non-local needs `GW_ALLOW_NON_LOCAL=true`) |
| `GW_STORE` | `redis` | `redis` (survives restarts) or `memory` (nothing to install) |
| `GW_REDIS_URL` | `redis://127.0.0.1:6379/0` | gw's data is under `gw:` names |
| `GW_CONFIG_DIR` | `~/.config/gw` | services and keys |
| `GW_LOG_DIR` | `~/.local/state/gw/logs` | the call log |
| `RUST_LOG` | `info` | how much `gw serve` prints |

## Layout

```
crates/
  gw-core/                 rules and data; knows no vendor and no web framework
    src/
      constants.rs         every fixed value of the core
      settings.rs          GW_* environment variables
      error.rs             errors the gateway returns to callers
      credential.rs        one API key, hard to leak
      clock.rs             where "now" comes from (a fake one in tests)
      call_log.rs          one JSON line per call, read back by `gw logs` / `gw why`
      service/             what a service file may contain
      config_dir/          services and keys on disk
      policy/              decisions: classify errors, backoff, days, models, usage
      store/               which keys rest, calls counted (memory or Redis + Lua)
  gw-server/               talks to the outside world; builds the `gw` binary
    src/
      main.rs              entry point: sends each command to its function
      cli.rs               what can be typed
      server.rs            `gw serve`: load everything, then listen
      app.rs               HTTP routes
      proxy/               forwarding: pick a key, send, stream back, retry
      status.rs            GET /_gw/status
      api_error.rs         errors as HTTP responses
      commands/            `gw service`, `gw keys`, `gw status/why/logs`
      templates.rs         built-in service YAML
      constants.rs         fixed values of this crate
    templates/             gemini.yaml, openai.yaml, elevenlabs.yaml, apify.yaml
    tests/proxy.rs         end-to-end tests against a fake vendor
scripts/                   fake vendor, SDK check, smoke.sh
```

## Where a value belongs

| Kind of value | Where |
|---|---|
| Anything about one vendor: URL, limits, reset time, error text | that service's YAML |
| A fixed value of the core | `gw-core/src/constants.rs` |
| A fixed value of the HTTP layer or command line | `gw-server/src/constants.rs` |
| Something that differs per machine | a `GW_*` environment variable |
| Test data | next to the test |

## Check

```bash
cargo fmt
cargo test                                   # add GW_TEST_REDIS_URL=... to test Redis too
cargo clippy --all-targets -- -D warnings
scripts/smoke.sh                             # the real binary, end to end
```
