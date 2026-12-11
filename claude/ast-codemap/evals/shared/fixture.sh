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

mkdir -p src/db src/api src/util tests
cat > src/db/query.ts <<'EOF'
export function runQuery(sql: string): string[] {
  return [sql];
}
EOF
cat > src/api/users.ts <<'EOF'
import { runQuery } from "../db/query";

export function listUsers(): string[] {
  return runQuery("select * from users");
}
EOF
cat > src/api/orders.ts <<'EOF'
import { runQuery } from "../db/query";

export function listOrders(): string[] {
  return runQuery("select * from orders");
}
EOF
cat > src/app.ts <<'EOF'
import { listOrders } from "./api/orders";
import { listUsers } from "./api/users";

export function main(): number {
  return listOrders().length + listUsers().length;
}
EOF
cat > src/util/format.ts <<'EOF'
export const queryHelpText = "runQuery from src/db/query.ts returns one row per statement";

export function formatName(name: string): string {
  return name.trim();
}
EOF
cat > tests/orders.test.ts <<'EOF'
import { listOrders } from "../src/api/orders";

test("orders", () => {
  expect(listOrders()).toHaveLength(1);
});
EOF
cat > package.json <<'EOF'
{
  "name": "eval-fixture",
  "private": true,
  "scripts": { "test": "jest" }
}
EOF
cat > tsconfig.json <<'EOF'
{
  "compilerOptions": { "strict": true, "module": "esnext", "moduleResolution": "bundler" },
  "include": ["src", "tests"]
}
EOF
git add -A
git commit -q -m "fixture"
"$codemap" init > /dev/null
"$codemap" index > /dev/null
