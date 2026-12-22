# Backupper

Programa para Windows que salva pastas num pendrive ou HD externo antes de formatar o PC.
Um `.exe` só, sem instalação. Feito em Rust, com a janela em Slint.

Textos do programa, comentários, commits e respostas: em português do Brasil, com palavras
simples.

## Prioridades

1. **Não perder arquivos.** Quem usa vai formatar o PC confiando no backup.
2. **Leve.** Precisa abrir rápido e rodar bem em PC velho, mesmo sem driver de vídeo.
3. **Fácil de usar.** Na dúvida, menos opções na tela.

## O que não pode quebrar

- Os arquivos originais nunca são alterados nem apagados.
- Cada backup vai para uma pasta nova, nunca por cima de outro.
- A pasta só perde o "(incompleto)" do nome quando a cópia termina.
- Tudo o que foi gravado é relido do disco e comparado com o original.
- Um arquivo com problema não para o backup: vira uma falha, com o motivo, na tela e no
  relatório.

## Onde fica cada coisa

- `src/main.rs`: liga a janela ao resto. O trabalho demorado roda em outras threads.
- `src/copia.rs`: copia, confere e escreve o relatório.
- `src/pastas.rs`: encontra e mede as pastas. `src/discos.rs`: lista os discos.
- `src/programas.rs`: a lista de programas instalados, que vai junto com o backup.
  `src/lista.html` é o modelo da página.
- `src/barra.rs`: o andamento no ícone da barra de tarefas.
- `src/versoes.rs`: aviso de versão nova, pelas Releases do GitHub.
- `ui/janela.slint`: todas as telas. As cores ficam em `Cores`.
- `build.rs`: gera o ícone do `.exe` a partir dos SVGs de `assets/`.

## Compilar e testar

```
cargo test
cargo build --release
```

- Precisa das Build Tools do Visual Studio (C++). Não troque para a variante GNU do Rust: ela
  compila, mas o programa quebra ao abrir.
- Feche o programa antes de compilar, senão o Windows não deixa trocar o `.exe`.
- Teste com poucos MB de arquivos falsos, nunca com pastas reais grandes.
- Para testar pela janela sem tocar nas pastas reais, use a feature `teste`, que também anda
  devagar para dar tempo de ver a tela:

  ```
  BACKUPPER_TESTE=<pasta> cargo run --release --features teste
  ```

  A pasta deve ter `Área de Trabalho`, `Documentos`, `Downloads`, `Imagens`, `Vídeos`,
  `Músicas`, `raiz` (faz o papel de `C:\`, e `raiz\Users\Eu`, o da pasta da pessoa) e `destino`. `BACKUPPER_VERSAO=1.0.0-beta.1` finge uma
  versão antiga, para ver o aviso de atualização.
- Depois, compile de novo sem `--features teste`: o modo de teste não pode ir para ninguém.

## Lançar uma versão

1. Mude a `version` no `Cargo.toml` e compile, para atualizar o `Cargo.lock`.
2. Escreva a seção `## <versão>` no `CHANGELOG.md`, para quem usa o programa. Ela vira o texto
   da Release.
3. Se a tela inicial mudou, refaça o print do README (`assets/tela.png`).
4. Faça o commit, crie a tag `v<versão>` e envie os dois. Só envie com autorização: a tag
   publica a Release sozinha.

O GitHub leva uns 10 minutos: testa primeiro e só compila e publica se os testes passarem.
Tags com hífen (`v1.0.0-beta.1`) saem como Pre-release.

## Cuidados

- O selo "Made with Slint" no README é exigido pela licença gratuita do Slint. Não remova.
- O repositório é público: não coloque aqui nem no código dados pessoais, senhas ou caminhos de
  pastas de alguém.
