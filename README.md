<p align="center">
  <img src="assets/icone.svg" alt="Ícone do Backupper" width="128">
</p>

<h1 align="center">Backupper</h1>

<p align="center">
  Salve suas pastas antes de formatar o PC: escolha o que copiar, o disco e clique em <b>Fazer backup</b>.
</p>

<p align="center">
  <img src="assets/tela.png" alt="Janela do Backupper, com a lista de pastas, os discos e o botão Fazer backup" width="580">
</p>

## Download

Baixe o `Backupper.exe` na página de [Releases](https://github.com/CaioC29/Backupper/releases). Funciona no Windows 10 e 11 de 64 bits.

Não precisa instalar nada: copie para um pendrive e abra em qualquer PC.

> [!WARNING]
> O Backupper ainda é um **beta**. Antes de formatar, abra a pasta do backup e confira se está tudo lá.

### Aviso ao abrir pela primeira vez

O programa é gratuito e não tem uma assinatura digital paga, então o Windows pode avisar que não o conhece. Se aparecer *"O Windows protegeu o computador"*, clique em **Mais informações** e depois em **Executar assim mesmo**.

## Como usar

1. Conecte o pendrive ou HD externo. Ele aparece na lista em alguns segundos.
2. Marque as pastas que quer salvar. Em **Adicionar pasta…**, escolha outras que não estejam na lista.
3. Confira o disco em **Onde guardar** e clique em **Fazer backup**.
4. No fim, veja se algo falhou e clique em **Abrir pasta** para conferir os arquivos.

Cada backup vai para uma pasta nova, com o nome do PC, a data e a hora. Para trocar o nome do PC por outro, clique em **Mudar**.

## O que ele faz

- **Encontra as pastas certas**, mesmo que o OneDrive ou você as tenha mudado de lugar
- **Mostra as pastas esquecidas** em `C:\` e na sua pasta de usuário, e avisa se o PC tem outras contas, para você não formatar sem saber que elas existem
- **Mostra o tamanho** de cada pasta e avisa se não couber no disco
- **Mostra cada arquivo** enquanto copia e confere, com um ✓ ou o motivo da falha
- **Mostra o andamento no ícone** da barra de tarefas, para você acompanhar com a janela minimizada
- **Confere a cópia**: relê tudo o que gravou e compara com o original
- **Mostra o que falhou** e por quê, sem parar por causa de um arquivo com problema
- **Deixa um relatório** na pasta do backup
- **Lista os programas instalados**, numa página que abre no navegador, para você saber o que instalar de novo (os programas em si não são copiados). Dá para salvar só a lista, desmarcando todas as pastas
- **Avisa quando sai uma versão nova**, com um link para baixar
- **Não mexe nos seus arquivos** e nunca grava por cima de outro backup

## Bom saber

- Se o backup for cancelado ou interrompido, a pasta fica com **(incompleto)** no nome.
- Arquivos que estão só na nuvem do OneDrive não são copiados. O programa avisa quantos são, e o relatório diz quais.
- Atalhos que levam a outra pasta (junções e links) não são seguidos. O relatório diz quais são e aonde levam. Os atalhos comuns, como os da Área de Trabalho, são copiados normalmente.
- Muitos pendrives usam o formato FAT32, que não aceita arquivos de mais de 4 GB. O programa avisa quando isso acontecer. Formatar o pendrive em exFAT resolve, mas apaga o que há nele.
- Só são salvas as pastas marcadas na lista. Programas, jogos instalados e senhas do navegador ficam de fora.
- Dentro da sua pasta de usuário (`C:\Users\SeuNome`), o programa não mostra as pastas ocultas, as que começam com ponto, como `.ssh`, nem os arquivos soltos. Se precisar de uma dessas pastas, use **Adicionar pasta…**. Os arquivos soltos, copie à mão.

As novidades de cada versão estão no [CHANGELOG](CHANGELOG.md). Se encontrar algum problema, [abra uma issue](https://github.com/CaioC29/Backupper/issues).

## Compilando o código

É preciso ter o [Rust](https://rustup.rs) e as ferramentas de compilação C++ da Microsoft (Build Tools do Visual Studio).

```
cargo build --release
```

O programa fica em `target\release\backupper.exe`.

## Créditos

A interface é feita com o Slint.

<a href="https://slint.dev"><img src="assets/feito-com-slint.png" alt="Made with Slint" width="160"></a>
