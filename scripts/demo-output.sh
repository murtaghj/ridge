#!/bin/sh
# Run in a fresh Ridge tab. These are fictional results, never executed.
set -eu
cd "$(dirname "$0")/.."
: "${RIDGE_BIN:?Run this demo inside a Ridge tab}"
attach() { "$RIDGE_BIN" show --attach "$@" >/dev/null; }

attach --compare docs/screenshots/needs-you.png assets/RidgeAbout.png
attach --json - <<'JSON'
{"change":"retry guard","checkout":{"requests":3,"captures":1},"latency_ms":{"success":182,"retry":390}}
JSON
attach --chart - <<'CSV'
Scenario,ms
Success (previous),240
Success (current),182
Retry (previous),604
Retry (current),390
CSV
attach --tests - <<'TAP'
ok 1 - successful checkout
ok 2 - retry after timeout
not ok 3 - rollout window confirmed
  expected confirmation, still waiting
TAP
attach --diff - <<'PATCH'
diff --git a/checkout.rs b/checkout.rs
--- a/checkout.rs
+++ b/checkout.rs
@@ -1,3 +1,5 @@
 fn checkout(order: &Order) {
-    capture(order);
+    if !order.paid() {
+        capture(order);
+    }
 }
PATCH
"$RIDGE_BIN" show docs/output-example.md
