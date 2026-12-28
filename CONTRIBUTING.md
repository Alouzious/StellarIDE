# Contributing to StellarIDE

Thanks for your interest in contributing! This guide covers setting up the project, making a change, and opening a pull request.

## Set up the project

StellarIDE has a React/Vite frontend, a Rust/Axum backend, and a PostgreSQL database. Choose either Docker Compose (the quickest way to run the full app) or run the frontend and backend directly on your machine.

### Option 1: Docker Compose

You’ll need [Docker](https://docs.docker.com/get-docker/) with Docker Compose v2.

1. Clone the repository and enter it:

   ```bash
   git clone https://github.com/Alouzious/StellarIDE.git
   cd StellarIDE
   ```

2. Create the Compose environment file:

   ```bash
   cp .env.example .env
   ```

   Set `JWT_SECRET` to a random string of at least 32 characters. Keep the example `DATABASE_URL` host as `postgres` so the backend can reach the Compose database. Set `SOROBAN_EXECUTION_MODE=local` for the backend container. OAuth and AI credentials are optional; without them, GitHub/Google sign-in and AI features are unavailable. If enabling OAuth with Compose, also set `FRONTEND_URL=http://localhost:3000`.

3. Build and start the services:

   ```bash
   docker compose up --build
   ```

   Open the frontend at <http://localhost:3000>. The backend health endpoint is <http://localhost:8080/api/v1/health>. Stop the services with `Ctrl+C`; run `docker compose down` to stop and remove the containers.

### Option 2: Run the frontend and backend directly

You’ll need Node.js 24+, Rust/Cargo, and PostgreSQL. Docker Compose can start just the database:

```bash
docker compose up -d postgres
```

In one terminal, configure and start the backend:

```bash
cd backend
cp .env.example .env
```

Edit `backend/.env` so `DATABASE_URL` points to your local database (the Compose database is `postgresql://stellaride_user:secure_password@localhost:5432/stellaride`) and set `SOROBAN_EXECUTION_MODE=local`. Then run:

```bash
cargo run
```

The backend starts at <http://localhost:8080> and runs database migrations on startup.

In another terminal, configure and start the frontend:

```bash
cd frontend
cp .env.example .env
npm ci
npm run dev
```

Open <http://localhost:5173>. The frontend’s `VITE_API_URL` should be `http://localhost:8080`.

To compile, test, deploy, or audit Soroban contracts in local mode, install the Stellar CLI and add Rust’s `wasm32-unknown-unknown` target:

```bash
rustup target add wasm32-unknown-unknown
```

### Optional integrations

GitHub/Google OAuth and Groq-powered AI features require credentials. See the environment file comments and the [README setup notes](README.md#oauth-setup) for configuration. Do not commit `.env` files, API keys, or other secrets.

## Make and verify a change

Start from an up-to-date `main` branch and create a descriptive branch:

```bash
git switch main
git pull --ff-only
git switch -c feat/short-description
```

Use `fix/short-description` for bug fixes or `docs/short-description` for documentation changes. Keep the change focused, and add or update tests when changing behavior.

Before opening a pull request, run the checks relevant to your changes:

```bash
# Frontend
cd frontend
npm run lint
npm run build

# Backend (from the repository root)
cd ../backend
cargo check
cargo test
```

Review `git diff` and `git status` to ensure you are only including intended files. Commit with a clear message, then push your branch:

```bash
git add path/to/changed-files
git commit -m "feat: describe the change"
git push -u origin feat/short-description
```

## Open a pull request

Open a pull request on [GitHub](https://github.com/Alouzious/StellarIDE/compare) from your branch into `main`. In the description, explain what changed and why, link any related issue, and include the checks you ran. Add screenshots for visible UI changes. If your proposal involves a large or breaking change, open an issue to discuss it before investing in implementation.
