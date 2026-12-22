# Open questions: rusty-remind-me

Generated from remind-me on 2026-12-21 by `rusty-remind-me export --template questions --project rusty-remind-me`; do not hand-edit.
Q1001 and up are global; lower numbers are this project's legacy numbers.

- [ ] Q1005 (2026-12-09, n): R4 hive switch (cutover plan Q9 follow-up to Q1004, D1072): which tunnel hostname and ingress rule does memory.baileyfam.us point to at the switch, and where does the claude.ai connector (remote MCP) container run on hive? The hive pod shows no connector container, and the current remindme host runs one. Needed: (1) the Cloudflare Tunnel public hostname entry and its service target for memory.baileyfam.us after the repoint (hive's Traefik route to port 5199, as memory-hive.baileyfam.us does today, or the tunnel straight to the pod); (2) whether the connector runs as a fourth container in the pod, as its own rootless container, or stays on the remindme host until retired. Recommend: repoint the existing tunnel hostname to hive's Traefik route (same as memory-hive), connector as a fourth container in the pod, decided when the Quadlets are written (phase C), checked on the dry copy before gate F. Owner of the answer is Nano or whoever holds the tunnel and Traefik config; the caller can read the remindme host's tunnel config and the homelab-images Traefik file to propose exact values. — interim: Build steps do not depend on it; resolve before the Quadlets are written (phase C) and before gate F (the switch). Do not repoint memory.baileyfam.us until answered. recommend: Repoint the tunnel hostname to hive's Traefik route; connector as a fourth container in the pod
- [ ] Q1027 (2026-12-16, n): Split logs and global numbers (#1712, D1154/D1155): `ref:<P>` only reaches legacy rows. A globally numbered row takes a bare `D1xxx`/`Q1xxx` ref, so it can't carry a prefix. Example: rusty_term gui-design D1087/D1088 ([memory id], [memory id]) carry no `gui-design` prefix and inconsistent memory tags (`gui-design` vs `ui-design`), so under `--except ref:gui-design` they would render in rusty_term's handoff log, not gui-design's. Millwright's questions have the same problem: Nano's QUESTIONS.md uses letter codes (E1, M4, X1) and the handoff OPEN_QUESTIONS.md uses Q<n>, but a new question of either kind takes Q1001+, and questions carry no tag. How should new rows be routed to the right file of a split pack? — interim: Build D1155 as specified. The Millwright decisions split (tag:default) is unaffected. Don't switch rusty_term's two logs or Millwright's two question files to generated until this is answered. recommend: The rusty-term expert decides its pack's rule: either new gui-design rows go to one log and gui-design's file freezes at its legacy rows, or gui-design rows must carry the memory tag `gui-design` and F gains a third kind `label:<t>`, added in the PR that first needs it. The millwright-expert decides the questions split the same way, for example by `metadata.blocking` or by a label.
- [ ] Q1048 (2026-12-21, n): Revision text after the hive strip (card #1655, D1213, follows Q64/D1046). On hive, 3,664 old revisions still hold 201,322,780 bytes (about 192 MiB) of dialog text in the main store. They are pre-#408 `recapture` revisions, and the strip did not touch them. The pre-strip backup /data/backups/[backup].* and earlier backups hold dialog text too. So "no dialog text in memories" (D219) is still not true for revision history or backups. Should that text be removed, and how? Options: a) leave it; b) strip the text from those revisions only, as its own designed step, after first checking that every one is covered by an intact dialog store blob; c) b plus a retention rule for backups that hold dialog text. Removing either is a deletion (D3), and whether revision text counts as a dialog under D13/D80 is itself unsettled. — interim: a (leave it). Nothing removes revisions or backups until Nano answers. recommend: Decide when Nano wants the main store fully free of dialog text. If so, b as its own design and PR, run on hive only on his typed go.
- [x] Q6 → D1050
- [x] Q7 → D1024
- [x] Q8 → D1025
- [x] Q15 → D1049
- [x] Q16 → D1051
- [x] Q20 → D1065
- [x] Q24 → D1052
- [x] Q29 → D1028
- [x] Q30 → D1029
- [x] Q31 → D1030
- [x] Q32 → D1031
- [x] Q35 → D1034
- [x] Q36 → D1035
- [x] Q39 → D1036
- [x] Q41 → D1012
- [x] Q44 → D1037
- [x] Q45 → D1038
- [x] Q46 → D1013
- [x] Q47 → D1039
- [x] Q48 → D1040
- [x] Q49 → D1041
- [x] Q52 → D1014
- [x] Q53 → D1042
- [x] Q54 → D1043
- [x] Q55 → D1044
- [x] Q56 → D1045
- [x] Q60 → D1047
- [x] Q62 → D1048
- [x] Q63 → D1022
- [x] Q64 → D1046
- [x] Q68 → D1053
- [x] Q71 → D1016
- [x] Q72 → D1017
- [x] Q1001 → D1002
- [x] Q1002 → D1003
- [x] Q1003 → D1004
- [x] Q1004 → D1072
- [x] Q1037 → D1175, D1178
- [x] Q1038 → D1178
- [x] Q1041 → D1193
- [x] Q1043 → D1203
<!-- remind-me sha256:b19ca09c0c0cbc85f3bc04b094360725531ed655814e16f4bd0fefe53adecf26; verify: sed '$d' FILE | sha256sum -->
