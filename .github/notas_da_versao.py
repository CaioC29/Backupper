"""Mostra a seção de uma versão do CHANGELOG.md (vira o texto da Release).

Uso: python .github/notas_da_versao.py 1.0.0-beta.1

Termina com erro se a seção não existe ou está vazia.
"""

import sys
from pathlib import Path

version = sys.argv[1]
changelog = Path(__file__).resolve().parent.parent / "CHANGELOG.md"

notes = []
inside = False
for line in changelog.read_text(encoding="utf-8").splitlines():
    if line.startswith("## "):
        inside = line[3:].strip() == version
    elif inside:
        notes.append(line)

text = "\n".join(notes).strip()
if not text:
    sys.exit(f"Falta a seção '## {version}' no CHANGELOG.md (ou ela está vazia).")

sys.stdout.reconfigure(encoding="utf-8")
print(text)
