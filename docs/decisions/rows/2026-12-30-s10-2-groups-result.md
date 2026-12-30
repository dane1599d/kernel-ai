needed-by: ADR 0010, spike S10-2 "groups and swap" (run 2026-11-25; written down 2026-12-30)
decision: S10-2 failed its bar: a model shown only the names of apps' actions got 90 of 120 tasks, and one shown every action in full got 118; v0.2.0 ships as it is, and this is settled before apps bring actions of their own
---
**The test:** eight made-up apps (a to-do list, a timer, weather and so on) and 120 requests, on Qwen3-4B-Instruct-2507 Q4_K_M, on GitHub runners. *Flat* shows the model every app's actions in full, at 4,096 positions. *Index* shows one line of action names for each app; the model names an action first and gets that app's full lines for a second round, at 3,072 positions. *Described* is index with a few words beside each name. The bar was at most 2 points under flat, and the right app on at least 95% of the 80 requests that need one app.

- Flat: 118 of 120 tasks, the right app on 79 of 80.
- Index: 90 of 120, and 64 of 80.
- Described: 104 of 120, and 71 of 80.

Runs 45539452055 (index and flat, main at bb9668cd) and 45745176104 (all three, main at db814255); the two agree on every figure they share. The model draws with one fixed seed, so this is one sample, but no arm came near the bar. Most of the misses were the model saying that it had no such action, or asking back. **What it means:** the shipped system uses the index form for the built-in apps. Those are not these made-up ones, and actbench judges them. The result counts when apps bring actions of their own: ADR 0010 then asks for the flat form with a larger context, which costs memory and is the founder's to decide. The spike's test harness has been removed from main; commit db814255 holds it and all three forms.
