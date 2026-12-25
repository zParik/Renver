"""Run with: python3 .github/check-form/test.py"""

import pathlib
import re
import unittest

import check

ROOT = pathlib.Path(__file__).parents[2]
TICKED = "- [x] AI wrote part of this."
LIST = re.search(r"^```\n(AI tool.*?)^```", (ROOT / "AI_GUIDELINES.md").read_text(), re.S | re.M).group(1)


def filled():
    return "\n".join(re.sub(r"\s{2,}\(.*\)$", "", line) + " an answer (with brackets)" for line in LIST.splitlines())


class Check(unittest.TestCase):
    def test_people_are_left_alone(self):
        template = (ROOT / ".github/pull_request_template.md").read_text()
        for text in ("", "fixes it", template):
            self.assertEqual(check.empty("pull", text), [])
        for text in ("", "it crashes", "### Renver version\n\n_No response_\n\n- [ ] AI wrote this."):
            self.assertEqual(check.empty("issue", text), [])

    def test_a_pull_request_by_ai_needs_the_whole_list(self):
        self.assertEqual(check.empty("pull", TICKED), check.PULL)
        self.assertEqual(check.empty("pull", LIST), check.PULL, "the hints are no answers")
        self.assertEqual(check.empty("pull", TICKED + "\n```\n" + filled() + "\n```\n"), [])
        self.assertEqual(check.empty("pull", TICKED + "\r\n" + filled().replace("\n", "\r\n")), [])

    def test_the_tool_may_be_left_out_and_answers_may_go_below(self):
        text = "\n".join(line for line in filled().splitlines() if not line.startswith("AI tool"))
        self.assertEqual(check.empty("pull", text), [])
        below = "\n".join(label + "\nan answer" for label in check.PULL)
        self.assertEqual(check.empty("pull", below), [])
        self.assertEqual(check.empty("pull", below.replace("Issue:\nan answer", "Issue:")), ["Issue:"])

    def test_the_check_and_the_forms_name_the_same_fields(self):
        for form, fields in (("bug", check.BUG), ("feature", check.FEATURE)):
            text = (ROOT / f".github/ISSUE_TEMPLATE/{form}.yml").read_text()
            self.assertEqual(re.findall(r"^      label: (.*)$", text, re.M)[:-1], fields)
            self.assertRegex(text, r"        - label: AI wrote")
            self.assertNotIn("required: true", text)

    def test_an_issue_by_ai_needs_every_field(self):
        for fields in (check.BUG, check.FEATURE):
            form = "\n\n".join(f"### {name}\n\nan answer" for name in fields) + "\n\n### AI\n\n- [X] AI wrote this."
            self.assertEqual(check.empty("issue", form), [])
            gap = form.replace(f"### {fields[1]}\n\nan answer", f"### {fields[1]}\n\n_No response_")
            self.assertEqual(check.empty("issue", gap), [fields[1]])
        self.assertEqual(check.empty("issue", "- [x] AI wrote this"), check.BUG)


if __name__ == "__main__":
    unittest.main()
