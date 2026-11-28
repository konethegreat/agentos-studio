## Summary

What changed, in two or three lines.

## Why

The problem this solves, or the mission and goal it closes.

## Verification

- [ ] `cargo test --lib -j 2` (or the targeted suite, named below)
- [ ] `cargo clippy --all-targets -j 2 -- -D warnings`
- [ ] `npm run build`
- [ ] `npm run check:dashes`
- [ ] README and every affected doc updated

Targeted suite and result:

## Checklist

- [ ] No secrets, no `.env` files, no tokens in code or logs
- [ ] No em dashes or en dashes anywhere
- [ ] No placeholder markers or stubbed implementations
- [ ] The change is limited to what the task needs