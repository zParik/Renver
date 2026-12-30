#!/bin/sh
# Makes the Noto fonts in crates/nvr-core/assets, for the letters that Archivo
# does not have: downloads the release files into the work folder, checks them,
# writes the lists of characters in packaging/fonts, and cuts each font down to
# what the settings panel needs. The fonts and lists are checked in, so this is
# only run when one of them is to change.
#   packaging/fonts.sh WORK
set -eu

[ $# -eq 1 ] || { echo "usage: $0 WORK" >&2; exit 2; }
for tool in python3 pyftsubset unzip curl sha256sum; do
    command -v "$tool" >/dev/null || { echo "$0: $tool is missing (pyftsubset is part of fonttools)" >&2; exit 1; }
done
mkdir -p "$1"
work=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
assets=$here/../crates/nvr-core/assets
lists=$here/fonts

# fetch URL SHA-256: downloads the file once, and stops if it is not the one
# that the fonts were made from.
fetch() {
    zip=$work/${1##*/}
    if [ ! -f "$zip" ]; then
        curl -fL -o "$zip.part" "$1"
        mv "$zip.part" "$zip"
    fi
    sum=$(sha256sum "$zip" | cut -d' ' -f1)
    [ "$sum" = "$2" ] || { echo "$0: the SHA-256 of $zip is $sum, not $2" >&2; exit 1; }
}

noto=https://github.com/notofonts
fetch "$noto/latin-greek-cyrillic/releases/download/NotoSans-v2.015/NotoSans-v2.015.zip" 0c34df072a3fa7efbb7cbf34950e1f971a4447cffe365d3a359e2d4089b958f5
fetch "$noto/arabic/releases/download/NotoSansArabic-v2.013/NotoSansArabic-v2.013.zip" 1301aceaea84c501cf2e6dcfb3182e2328c8eae5725817fcb239672bda7154f1
fetch "$noto/noto-cjk/releases/download/Sans2.004/08_NotoSansCJKsc.zip" a927e56f53bd6c3b920bc139c0b94aa36c7d9ad0cf009b159437a1a003581140
fetch "$noto/noto-cjk/releases/download/Sans2.004/06_NotoSansCJKjp.zip" bf5b26feb83ee02533d4eb4a127bd90ed9d42bdd7ca7cb6e4030b2f21ef55cc5
fetch "$noto/noto-cjk/releases/download/Sans2.004/07_NotoSansCJKkr.zip" e26fcf98e75176d24984875377ab921dbb46055b88ed4a39454d91d6146c5654

# The characters of the national standards for Chinese, Japanese and Korean,
# one row of a standard to a line.
mkdir -p "$lists"
python3 -I - "$lists" <<'PYTHON'
import sys

def row(codec, number):
    line = ""
    for cell in range(1, 95):
        try:
            line += bytes((0xA0 + number, 0xA0 + cell)).decode(codec)
        except UnicodeDecodeError:
            pass  # No character stands there.
    return line

for name, codec, rows in (
    # GB 2312: signs, and the 3,755 characters of level 1.
    ("sc", "gb2312", [*range(1, 4), *range(16, 56)]),
    # JIS X 0208: signs, letters, kana, and the kanji of level 1.
    ("jp", "euc_jp", [*range(1, 6), *range(16, 48)]),
    # KS X 1001: signs, letters, and the 2,350 syllables.
    ("kr", "euc_kr", [*range(1, 5), *range(16, 41)]),
):
    with open(f"{sys.argv[1]}/{name}.txt", "w", encoding="utf-8", newline="\n") as file:
        file.writelines(row(codec, number) + "\n" for number in rows)
PYTHON

unpacked=$(mktemp -d "$work/unpacked.XXXXXX")
trap 'rm -rf "$unpacked"' EXIT

# take ZIP MEMBER: unpacks one file of a release and says where it is.
take() {
    unzip -o -q -j "$work/$1" "$2" -d "$unpacked/${1%.zip}"
    echo "$unpacked/${1%.zip}/${2##*/}"
}

# cut_font FONT NAME OPTIONS: writes the cut font into the assets. Hints are of
# no use to the panel's text code.
cut_font() {
    font=$1 name=$2
    shift 2
    pyftsubset "$font" --output-file="$assets/$name" --no-hinting --desubroutinize "$@"
}

for weight in Regular SemiBold; do
    font=$(take NotoSans-v2.015.zip "NotoSans/unhinted/ttf/NotoSans-$weight.ttf")
    cut_font "$font" "NotoSans-Cyrillic-$weight.ttf" --unicodes=U+0400-045F,U+2116 --layout-features=''

    # Arabic keeps every layout feature: its letters change shape by where
    # they stand in a word.
    font=$(take NotoSansArabic-v2.013.zip "NotoSansArabic/unhinted/ttf/NotoSansArabic-$weight.ttf")
    cut_font "$font" "NotoSansArabic-$weight.ttf" --unicodes=U+0600-06FF,U+200C-200F --layout-features='*'
done

# Noto Sans CJK has no semi-bold, and beside Archivo's semi-bold its medium
# looks light, so its bold stands for that one.
for weight in Regular Bold; do
    for language in "08 sc SC" "06 jp JP" "07 kr KR"; do
        set -- $language
        font=$(take "${1}_NotoSansCJK$2.zip" "NotoSansCJK$2-$weight.otf")
        cut_font "$font" "NotoSans$3-$weight.otf" --text-file="$lists/$2.txt" --layout-features=''
    done
done

# The licences, as they come with the fonts.
take NotoSans-v2.015.zip OFL.txt >/dev/null
cp "$unpacked/NotoSans-v2.015/OFL.txt" "$assets/NotoSans-OFL.txt"
take NotoSansArabic-v2.013.zip OFL.txt >/dev/null
cp "$unpacked/NotoSansArabic-v2.013/OFL.txt" "$assets/NotoSansArabic-OFL.txt"
take 08_NotoSansCJKsc.zip LICENSE >/dev/null
cp "$unpacked/08_NotoSansCJKsc/LICENSE" "$assets/NotoSansCJK-OFL.txt"
