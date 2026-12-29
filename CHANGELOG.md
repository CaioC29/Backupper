# Novidades de cada versão

<!--
Como usar: antes de lançar uma versão, crie uma seção no topo com o título
"## número da versão" (igual à version do Cargo.toml). O GitHub Actions copia o
texto da seção para a página da Release. Escreva para quem usa o programa.
-->

## 1.0.0-beta.7

### Melhorias

- **Cores e ícone novos:** o vermelho deu lugar ao turquesa, porque vermelho lembra erro. Agora, a cor que chama a atenção é o amarelo dos avisos. A página com a lista de programas também mudou.

### Correções

- Na tela final, o nome ou o caminho muito comprido de um arquivo que falhou não passa mais da borda da janela: ele quebra a linha e aparece inteiro.

## 1.0.0-beta.6

### Melhorias

- **Visual novo:** letras maiores nas três telas e mais espaço entre os itens da tela inicial. Durante a cópia, o tempo que falta aparece em destaque. Com a janela maximizada, se a tela tiver largura, o programa usa o espaço dos lados: as pastas e os discos ficam lado a lado, e a cópia mostra em que pasta está cada arquivo.
- **Tela final mais clara:** o que você precisa resolver antes de formatar o PC fica numa caixa amarela, separado do que é só bom saber.
- **Disco sugerido:** o disco mais indicado para o backup ganhou uma etiqueta. Se não houver nenhum seguro, o programa pede para conectar um HD externo ou pendrive.
- **Aviso de disco errado:** o programa não escolhe mais sozinho o disco do Windows, porque o backup sumiria ao formatar. Ele também percebe quando outra letra, como `D:`, é só uma divisão do mesmo disco, ou quando não dá para saber onde o disco fica. Você ainda pode escolher um desses, mas o aviso aparece ao lado do botão e na tela final. A exceção é a lista de programas sozinha: o Windows não deixa salvá-la direto no `C:`, então o botão fica desligado.
- **Mais pastas esquecidas:** o grupo "Outras pastas deste PC" agora mostra também as que estão soltas na sua pasta de usuário, como `Projetos` ou `Saved Games`, e a Pasta Pública, se houver algo nela, além das de `C:\`. A do OneDrive também aparece, porque pode ter arquivos que ainda não foram para a nuvem.
- **Outras contas do PC:** se mais alguém usa o PC, o programa avisa e mostra o nome. Para salvar as pastas dessa pessoa, entre na conta dela e abra o Backupper lá.
- **O relatório diz o que ficou de fora:** agora ele traz os nomes dos arquivos que estão só no OneDrive e dos atalhos que levam a outras pastas, com o lugar para onde cada um leva. A tela final também avisa quando houver um atalho desses.
- **Lembrete de remover com segurança:** aparece também para HD externo e quando a conferência é pulada.
- **Menos memória:** backups com muitos arquivos gastam bem menos memória, o que ajuda em PCs antigos.

### Correções

- Arquivos e pastas com ponto ou espaço no fim do nome, como `nota.`, agora são copiados. Antes, apareciam como falha.
- Se outro programa, como o antivírus, estiver usando a pasta do backup bem no final, o Backupper espera alguns segundos para tirar o "(incompleto)" do nome. Se não der, a tela explica que a cópia terminou.
- Cancelar no meio de um arquivo "somente leitura" não deixa mais um pedaço dele em pendrives FAT32.
- Um cartão de memória colocado com o programa aberto agora aparece na lista, mesmo em leitores que já têm uma letra no Windows.

## 1.0.0-beta.5

### Melhorias

- **Sites salvos como aplicativos:** na lista de programas, os sites que você salvou como aplicativo no navegador, como o WhatsApp Web ou o Planilhas Google, ficam num grupo próprio. Eles não precisam ser baixados: é só abrir o site de novo.
- **Data no formato do Brasil:** o nome da pasta do backup e o da lista de programas agora mostram dia, mês e ano, como em "Backup Notebook da Ana 21-12-2026 16h30". No relatório, a data aparece como 21/12/2026.

## 1.0.0-beta.4

### Novidades

- **Nome da pasta do backup:** em **Mudar**, troque o nome do PC por outro mais fácil de reconhecer, como "Notebook da Ana". A data e a hora continuam automáticas.
- **Lista de programas instalados:** cada backup traz o arquivo `Programas instalados.html`, para você saber o que instalar de novo. É uma página que abre no navegador, sem precisar de internet. Ela separa os programas, o que veio da Steam e da Epic Games, e os componentes do sistema. Se quiser, marque cada programa que já instalou de novo, para saber o que falta, e use a lupa ao lado do nome para pesquisá-lo no Google. O botão **Copiar lista** copia tudo em texto, para colar no Bloco de Notas. Quem receber a lista encontra o Backupper pelo link no fim da página. É só a lista: os programas não são copiados. Para salvar só ela, desmarque todas as pastas; se não quiser a lista, desmarque a caixinha.
- **Andamento no ícone da barra de tarefas:** acompanhe o backup com a janela minimizada. No fim, o ícone pisca e, se algo falhou, fica amarelo ou vermelho.

### Melhorias

- **Aviso de versão nova bem mais visível:** agora é uma faixa no topo da janela, com o botão para baixar.

### Correções

- **Disco desconectado durante a conferência:** o programa agora para e avisa. Antes, dizia "Backup concluído" e mostrava cada arquivo que faltava conferir como uma falha.

## 1.0.0-beta.3

### Novidades

- **Arquivos durante o backup:** uma lista mostra os últimos arquivos copiados ou conferidos, cada um com um ✓. Se algum falhar, ele fica no topo da lista, com o motivo, sem precisar esperar o final.

## 1.0.0-beta.2

### Novidades

- **Adicionar pasta:** salve qualquer pasta do PC, além das seis que já vêm na lista. Também dá para salvar só algumas pastas de dentro de Imagens, por exemplo: desmarque Imagens e adicione as que quiser. O X tira da lista, sem apagar nada.
- **Outras pastas em `C:\`:** um grupo que mostra as pastas fora do comum que o programa achar ali, para você não formatar sem saber que elas existem.
- **Todas as pastas:** uma caixinha marca ou desmarca a lista inteira de uma vez.
- **Abrir no Explorer:** um botão em cada linha abre a pasta, para você ver o que há dentro antes de decidir.
- **Aviso de versão nova:** quando sair uma atualização, um link aparece no canto da janela. O programa não se atualiza sozinho.

### Melhorias

- A janela abre no centro e se ajusta a telas pequenas.

## 1.0.0-beta.1

Primeira versão de teste do Backupper, o sucessor do [BackupScript](https://github.com/CaioC29/BackupScript).

**É um beta:** antes de formatar um PC, abra a pasta do backup e confira se está tudo lá.

- Salva Área de Trabalho, Documentos, Downloads, Imagens, Vídeos e Músicas, mesmo que tenham sido movidas de lugar
- Mostra o tamanho de cada pasta e se o backup cabe no disco escolhido
- Sugere o pendrive assim que ele é conectado e avisa se o destino for o disco do Windows
- Compara a cópia com o original no final
- Mostra o que falhou e por quê, e deixa um relatório na pasta do backup
- Um arquivo só, sem instalação, para Windows 10 e 11 (64 bits)

Se o Windows mostrar "O Windows protegeu o computador", clique em **Mais informações** e em **Executar assim mesmo**. O aviso aparece porque o programa não tem uma assinatura digital paga.
