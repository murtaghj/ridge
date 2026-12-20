# Checkout reliability

Sample report for **Ridge**. Use the **right arrow** to inspect the supporting output.

## Verification
- [x] Prevent duplicate captures
- [x] Run the retry suite
- [ ] Confirm the rollout window

| Scenario | Previous | Current |
| --- | --- | --- |
| Success | 240 ms | 182 ms |
| Retry | 604 ms | 390 ms |

~~~mermaid
flowchart LR
A[Checkout] --> B{Paid?}
B -->|Yes| C[Receipt]
B -->|No| D[Retry]
~~~

## Reproduce
~~~sh
cargo test --locked checkout
~~~
