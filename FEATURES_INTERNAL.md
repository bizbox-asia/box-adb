# Internal Features & Status (advanced)

Nội bộ — **không copy sang repo public `box-adb`**. Phần nâng cao của
learning loop, evaluation và policy chỉ nằm ở repo `adb-remote` và được push
lên remote `helium`.

Bản public nhẹ nằm ở [`FEATURES.md`](FEATURES.md) và [`FEATURES.vi.md`](FEATURES.vi.md).

## Legend

| Mark | Meaning |
| :---: | :--- |
| ✅ | Implemented on `main` |
| 🧪 | Implemented on a branch, not merged |
| ⬜ | Not implemented |
| 🚫 | Gated: chỉ làm khi có bằng chứng cần thiết |

## Learning & automation memory

- [ ] 🧪 `learn` / `tasks` / `recall` / `forget` — `feat/app-automation-memory`
- [ ] 🧪 Always-on `auto` mode (segment runs, learn from the log) — `feat/app-automation-memory`
- [ ] 🧪 `export-skill` (task → standalone `SKILL.md`) — `feat/app-automation-memory`
- [ ] 🧪 App map (screen clustering, retrieval, few-shot) — `feat/appmap`
- [ ] ⬜ App map exposed as MCP resources
- [ ] 🧪 MCP tool-call recorder
- [ ] 🧪 Guarded `wait` / `expect` inside MCP high-level workflows
- [ ] 🧪 `threads_post` (guarded Threads workflow)

## Evaluation & training

- [ ] 🧪 Decision harness (`scripts/decision_harness.py`) — `test/decision-eval-harness`
- [ ] 🧪 Eval harness (`scripts/eval_harness.py`) — `test/decision-eval-harness`
- [ ] ⬜ Eval on 60 real app tasks (cần sandbox account/device)
- [ ] 🚫 Fine-tuned policy — chỉ làm khi eval chứng minh có policy ceiling

## Branch map

| Branch | Nội dung nâng cao |
| :--- | :--- |
| `feat/app-automation-memory` | task memory, auto mode, export-skill, MCP recorder, workflow engine, `threads_post` |
| `feat/appmap` | app map: screen signature, clustering, retrieval, few-shot |
| `test/decision-eval-harness` | decision harness, eval harness, 68-case test plans |

## Quy tắc

- Chỉ chuyển 🧪 → ✅ sau khi merge vào `main` và có test.
- Không thêm các mục trong file này vào `FEATURES.md` public.
- Fine-tuned policy giữ 🚫 cho đến khi eval trên 60 task thật cho thấy lợi ích rõ ràng.
