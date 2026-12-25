"""Says which fields are empty in an issue or pull request that AI wrote.

Reads the text from BODY and the kind, `issue` or `pull`, from KIND. Prints the
empty fields, one per line. Prints nothing for what people wrote themselves:
the forms are optional for them.
"""

import os
import re

PULL = [
    "Issue:",
    "Searched for duplicates with these words:",
    "Tests of the Linux version:",
    "Tests of the Windows version:",
    "Tested on real computers:",
    "Tested in virtual machines:",
    "Features this reaches, and how I checked each:",
    "Optimization check:",
    "What was not tested:",
]
# May be left empty, but ends the field before it.
OPTIONAL = ["AI tool and what it did:"]
SEARCHED = "Words you searched for duplicates with"
BUG = [
    "What happened, and what did you expect?",
    "System and graphics card",
    "Renver version",
    "Output or log",
    SEARCHED,
]
FEATURE = [
    "What should Renver do, and what would you use it for?",
    "System and graphics card, if it matters",
    SEARCHED,
]


def by_ai(text):
    return re.search(r"^\s*[-*] \[[xX]\] AI wrote", text, re.M) is not None


def empty_in_pull(text):
    # The hints in brackets and the end of the code block are not answers.
    found = {}
    field = None
    for line in text.splitlines():
        label = next((label for label in PULL + OPTIONAL if line.strip().startswith(label)), None)
        if label:
            field, line = label, line.strip()[len(label):]
            line = re.sub(r"^\s{2,}\(.*\)\s*$", "", line)
        elif line.startswith(("```", "#")):
            field = None
        if field:
            found[field] = found.get(field, "") + line.strip()
    return [label for label in PULL if not found.get(label)]


def empty_in_issue(text):
    parts = re.split(r"^### (.*)$", text, flags=re.M)
    found = {name.strip(): value.strip() for name, value in zip(parts[1::2], parts[2::2])}
    fields = FEATURE if FEATURE[0] in found else BUG
    return [name for name in fields if found.get(name, "") in ("", "_No response_", "```shell\n\n```")]


def empty(kind, text):
    text = text.replace("\r\n", "\n")
    if kind == "pull":
        return empty_in_pull(text) if by_ai(text) or "Optimization check:" in text else []
    return empty_in_issue(text) if by_ai(text) else []


if __name__ == "__main__":
    print("\n".join(empty(os.environ["KIND"], os.environ.get("BODY", ""))))
