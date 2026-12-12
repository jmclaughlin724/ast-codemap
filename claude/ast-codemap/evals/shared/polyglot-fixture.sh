#!/bin/sh
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
codemap="$here/../../../../target/release/codemap"
if [ ! -x "$codemap" ]; then
  echo "eval fixture: $codemap is missing; run cargo build --release in the repository" >&2
  exit 1
fi

git init -q -b main
git config user.name "Eval Fixture"
git config user.email "eval@example.invalid"
git config commit.gpgsign false

mkdir -p .github src/ui src/db rust-core/src py/app go/cmd

cat > .github/CODEOWNERS <<'EOF'
/src/db/ @db-team
/src/ui/ @ui-team
EOF

cat > src/db/store.ts <<'EOF'
export function fetchLedger(accountId: string): number {
  return accountId.length;
}
EOF

cat > src/ui/panel.ts <<'EOF'
import { fetchLedger } from "../db/store";

export function renderPanel(accountId: string): string {
  return String(fetchLedger(accountId));
}
EOF

cat > rust-core/Cargo.toml <<'EOF'
[package]
name = "rust-core"
version = "0.1.0"
edition = "2024"
EOF

cat > rust-core/src/lib.rs <<'EOF'
pub fn compute_ledger_checksum(input: &str) -> usize {
    input.len()
}
EOF

cat > py/pyproject.toml <<'EOF'
[project]
name = "py-app"
version = "0.1.0"
EOF

cat > py/app/billing.py <<'EOF'
def compute_invoice_total(cents: int) -> int:
    return cents
EOF

cat > go/go.mod <<'EOF'
module example.invalid/codemap-eval

go 1.24
EOF

cat > go/cmd/main.go <<'EOF'
package main

func FormatReceipt(id string) string {
	return id
}
EOF

cat > package.json <<'EOF'
{
  "name": "polyglot-eval-fixture",
  "private": true,
  "scripts": { "test": "echo ok" }
}
EOF

cat > tsconfig.json <<'EOF'
{
  "compilerOptions": { "strict": true, "module": "esnext", "moduleResolution": "bundler" },
  "include": ["src"]
}
EOF

cat > .codemap.toml <<'EOF'
[coupling]
min_revs = 2
min_shared_revs = 2
min_coupling = 50

[[boundaries]]
name = "ui-no-db"
from = ["src/ui/**"]
deny = ["src/db/**"]
EOF

git add -A
git commit -q -m "initial polyglot fixture"

for rev in 1 2 3; do
  printf '\nexport const rev%s = %s;\n' "$rev" "$rev" >> src/db/store.ts
  printf '\nexport const uiRev%s = %s;\n' "$rev" "$rev" >> src/ui/panel.ts
  git add src/db/store.ts src/ui/panel.ts
  git commit -q -m "coupled update $rev"
done

"$codemap" index > /dev/null
