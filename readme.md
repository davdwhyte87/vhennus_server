# 🚀 Vhennus server

**Vhennus** is a Rust-based backend application designed for fast, secure, and scalable communication between users on the vhennus social media app. It supports real-time chatting, profile updates, image upload and downloads, voice calling etc.

---

## 📦 Features

- Real-time chatting (socet.io)
- Media posting, liking and commenting
- Postgresql database/migration
- Group chatting
- Group voice calling
- Profile setup, image upload
- Https protocol, Json based requests and responses

---

## ⚙️ Running the Server

> Requires **Rust** (2021 edition or newer)

### 1. Clone the repo

```bash
git clone https://github.com/davdwhyte87/vhennus_server.git
cd vhennus_server
```
### 2. Run the server
```bash
cargo build --release

cargo run --release
```

### VhennCoin node approval

VhennCoin nodes request approval automatically. The public join API is:

```text
GET  /api/v1/foundation/stake/{address}
POST /api/v1/foundation/join
GET  /api/v1/foundation/join/{node_public_key}
```

A node must first pay at least 100,000 VHN into the system stake wallet from the
stake wallet configured in `[node].stake_address` (any address). It polls the
public stake endpoint above until the deposit is finalised, then sends the
signed join request. The request includes the `chain_id` and `stake_address`;
the server rejects it unless the confirmed stake at that address is at least the
minimum.

The server verifies stake by querying running nodes. Configure one or more
independent nodes (comma-separated) and the expected chain id:

```text
VHENNCOIN_CHAIN_API_URLS=http://node1-api:8545,http://node2-api:8545
VHENNCOIN_CHAIN_ID=4242
```

With multiple observers, responses are quorum-checked, so one lying or lagging
observer cannot approve an unfunded node. A single observer is trusted, which is
only appropriate for local development. The node API must be reachable by the
Foundation server.

The node signs the join request with its identity key; the server verifies that
signature before recording it. Admins (role `ADMIN`) manage requests with:

```text
GET  /api/v1/auth/admin/foundation/requests
POST /api/v1/auth/admin/foundation/requests/{id}/approve
POST /api/v1/auth/admin/foundation/requests/{id}/reject
```

These admin routes use the same JWT auth as the rest of the server. Send the
signed JWT as the raw `Authorization` header value (the middleware decodes the
header directly; do not prefix it with `Bearer `).

Approving signs the node certificate, stores it in `vhenncoin_nodes`, and pushes
it to the node's admin TCP endpoint. If the push fails, the node receives the
certificate from its next join poll.

Admins can also sign a certificate offline and import it with
`POST /api/v1/auth/admin/foundation/nodes`.

The four Foundation key slots are hard-coded in `src/foundation/keys.rs`.
Built-in test private keys are only loaded when `APP_ENV=test` (or `dev`,
`development`, `local`). In production set `APP_ENV=prod` and provide
`FOUNDATION_PUBLIC_KEY_1..4` and `FOUNDATION_PRIVATE_KEY_1..4` (ideally from an
HSM/secret manager), or replace the constants.

### Postman


## 🤝 Contributing
Feel free to raise a PR, go through the list of issues and start a discussion if you need any help
## 🔐 License
MIT License © 2025 Vhennus team