#!/usr/bin/env python3
# check_traceability.py: confere se os requisitos da spec aparecem nos testes.
# Origem: ~/claude/kb/sdd/verificacao-e-rastreabilidade.md
# Uso: python check_traceability.py <spec.md> <diretorio_de_testes>
import pathlib
import re
import sys

ID = re.compile(r"\b(?:REQ|NFR)-\d+\b")
# Aceita "REQ-2" e também "test_req_2_nome". \b não serviria, porque "_" conta como letra.
ID_IN_TEST = re.compile(r"(?<![A-Za-z0-9])(?:REQ|NFR)[-_]\d+(?!\d)", re.IGNORECASE)


def normalize(raw: str) -> str:
    return raw.upper().replace("_", "-")


def main(spec_path: str, tests_dir: str) -> int:
    spec = set(ID.findall(pathlib.Path(spec_path).read_text(encoding="utf-8")))
    tests = set()
    for path in pathlib.Path(tests_dir).rglob("*"):
        if path.is_file():
            text = path.read_text(encoding="utf-8", errors="ignore")
            tests |= {normalize(m) for m in ID_IN_TEST.findall(text)}
    missing = sorted(spec - tests)
    unknown = sorted(tests - spec)
    for item in missing:
        print(f"SEM TESTE: {item}")
    for item in unknown:
        print(f"REQUISITO DESCONHECIDO: {item}")
    print(f"{len(spec) - len(missing)}/{len(spec)} requisitos citados em testes")
    return 1 if missing or unknown else 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__ or "Uso: check_traceability.py <spec.md> <dir_testes>")
    sys.exit(main(sys.argv[1], sys.argv[2]))
