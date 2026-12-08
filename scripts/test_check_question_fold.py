"""Tests for check_question_fold.py (Mill Board #1712)."""
import unittest

from check_question_fold import losses

OLD = """# Open questions
- [ ] Q6 (2026-11-16, n): Plain question.
- [ ] Q41 (2026-11-29, n for the fix; y before non-Linux): Conditional one.
- [ ] Q-MB1 (2026-12-07, y): Letter-coded.
- [x] Q5 → D16. (2026-11-16, n): Answered, not checked.
"""


class LossesTest(unittest.TestCase):
    def test_kept_questions_pass(self) -> None:
        new = (
            "- [ ] Q6 (2026-11-16, n): Plain question.\n"
            "- [ ] Q41 (2026-11-29, n): Blocking: n for the fix; y before non-Linux. Conditional one.\n"
            "- [x] Q-MB1 → D1010\n"
        )
        self.assertEqual(losses(OLD, new), [])

    def test_missing_question_is_reported(self) -> None:
        new = "- [ ] Q41 (2026-11-29, n): n for the fix; y before non-Linux\n- [ ] Q-MB1 (2026-12-07, y): x\n"
        self.assertEqual(losses(OLD, new), ["Q6: missing"])

    def test_lost_condition_is_reported(self) -> None:
        new = "- [ ] Q6 (2026-11-16, n): a\n- [ ] Q41 (2026-11-29, n): b\n- [ ] Q-MB1 (2026-12-07, y): c\n"
        self.assertEqual(
            losses(OLD, new),
            ["Q41: blocking condition lost: 'n for the fix; y before non-Linux'"],
        )

    def test_answered_old_questions_are_not_required(self) -> None:
        self.assertEqual(losses("- [x] Q5 → D16. (2026-11-16, n): a\n", ""), [])


if __name__ == "__main__":
    unittest.main()
