# mclaude-statusbar

Status line para o Claude Code CLI: tokens, janela de contexto e custo estimado em USD. Sem telemetria, sem daemon e 100% offline: nada no projeto acessa a rede durante o uso, e o binário é impedido pelo kernel de fazê-lo.

```
Opus 5.5 │ ctx ▓▓▓▓░░░░░░ 42% 420k/1M │ sess ▓▓░░░ 1.2M $1.23 │ hoje ▓░░░░ $4.56 │ 7d $31.20 │ 5h ▓░░░░ 12% 7d ▓▓░░░ 34%
```

| Segmento | Significado |
|---|---|
| `ctx ▓▓▓▓░░░░░░ 42% 420k/1M` | Uso da janela de contexto da sessão |
| `sess ▓▓░░░ 1.2M $1.23` | Sessão: input + cache writes + output, e custo (cache reads entram só no custo). A barra é a fração de `hoje` |
| `hoje ▓░░░░ $4.56` | Custo do dia local em todos os projetos. A barra é a fração de `7d` |
| `7d $31.20` | Custo dos últimos 7 dias em todos os projetos |
| `5h ▓░░░░ 12% 7d ▓▓░░░ 34%` | Rate limits, quando o Claude Code os informa (assinantes) |

Contexto e rate limits ficam verdes até 60%, amarelos até 85% e vermelhos acima disso. Defina `NO_COLOR=1` para desligar as cores.

Marcadores: `≥` custo mínimo (há modelo sem preço na tabela), `…` leitura inicial em andamento, `⚠sbx` sandbox não aplicado.

## O custo é uma estimativa

O valor é calculado a preço de lista da API, com a tabela embutida. Não é a sua fatura; em assinaturas, indica o equivalente na API.

**Ele tende a ficar abaixo do real.** Os transcripts não registram todas as chamadas à API, e custos de ferramentas de servidor, como web search, não entram. Em uma sessão real com muitas buscas, a status line mostrou $8,55, contra $9,63 registrados pelo Claude Code. A data da tabela aparece em `mclaude-statusbar --version`.

## Instalação

```sh
sh scripts/install.sh     # compila a partir de vendor/, sem rede
sh scripts/uninstall.sh   # restaura a status line anterior
```

## Garantias de segurança

Confira na sua máquina:

```sh
mclaude-statusbar selftest
```

- **Sem rede e sem novos processos:** seccomp nega as syscalls, além de `chmod`, `chown`, sinais a outros processos e `ioctl`.
- **Sem acesso às credenciais:** Landlock só libera `~/.claude/projects` (leitura) e o diretório de estado.
- **Sem conteúdo em disco:** o estado guarda só números e hashes, com permissão 0600.
- **Dependências:** 5 crates compiladas, fixadas e em `vendor/`. O diretório tem outras 6 que o `Cargo.lock` lista, mas que não entram no build.

Limites conhecidos: os backups `settings.json.bak-mclaude-*` não são apagados automaticamente. O Landlock não restringe `stat`, então metadados de arquivos continuam visíveis. O formato dos transcripts não é um contrato público e pode mudar. Só aarch64 e x86_64 têm seccomp; outras arquiteturas mostram `⚠sbx`.

## Desenvolvimento

```sh
sh scripts/verify.sh   # testes, rastreabilidade, dependências, lint
sh scripts/bench.sh    # latência, memória e tamanho, com metas (precisa do build de release)
```
