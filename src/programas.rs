//! A lista dos programas instalados, para saber o que instalar de novo depois de formatar.
//!
//! Só lê o registro do Windows, no mesmo lugar que a tela "Aplicativos instalados", e as
//! anotações da Epic Games, que não conta ao Windows os jogos que instala.

use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr,
};

use windows_sys::{Win32::System::Registry::*, core::w};

/// Onde o programa aparece na lista, nesta ordem
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grupo {
    Programas,
    Steam,
    Epic,
    Sites,
    Componentes,
}

#[derive(Debug, PartialEq)]
pub struct Programa {
    grupo: Grupo,
    nome: String,
    versao: String,
    fabricante: String,
}

/// Em ordem alfabética. None se não deu para ler a lista.
pub fn instalados() -> Option<Vec<Programa>> {
    // Os de 64 bits, os de 32 bits e os instalados só para este usuário
    let lugares = [
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER, 0),
    ];
    let mut programas: Vec<Programa> = lugares.into_iter().flat_map(|(raiz, bits)| ler(raiz, bits)).collect();
    if programas.is_empty() {
        return None;
    }
    if let Some(dados) = env::var_os("ProgramData") {
        programas.extend(da_epic(&PathBuf::from(dados).join(r"Epic\EpicGamesLauncher\Data\Manifests")));
    }
    Some(arrumar(programas))
}

/// Uma chave do registro aberta só para leitura, fechada sozinha quando sai de uso
struct Chave(HKEY);
impl Drop for Chave {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn ler(raiz: HKEY, bits: REG_SAM_FLAGS) -> Vec<Programa> {
    let caminho = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall");
    let mut chave = ptr::null_mut();
    if unsafe { RegOpenKeyExW(raiz, caminho, 0, KEY_READ | bits, &mut chave) } != 0 {
        return vec![];
    }
    let chave = Chave(chave);
    let mut programas = vec![];
    for i in 0.. {
        let mut sub = [0u16; 256]; // o maior nome de chave tem 255 letras
        let mut tamanho = sub.len() as u32;
        let fim = unsafe {
            RegEnumKeyExW(
                chave.0, i, sub.as_mut_ptr(), &mut tamanho,
                ptr::null(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(),
            )
        };
        if fim != 0 {
            break;
        }
        let chave_dele = String::from_utf16_lossy(&sub[..tamanho as usize]);
        // Os dois primeiros o Windows também esconde: peças de outros programas e atualizações
        let escondido = numero(&chave, &sub, w!("SystemComponent")) == Some(1)
            || valor(&chave, &sub, w!("ParentKeyName")).is_some()
            || ajuste_do_windows(&chave_dele);
        if let Some(nome) = valor(&chave, &sub, w!("DisplayName")).filter(|_| !escondido) {
            let desinstalar = valor(&chave, &sub, w!("UninstallString")).unwrap_or_default();
            let grupo = grupo(&chave_dele, &nome, &desinstalar);
            let mut versao = valor(&chave, &sub, w!("DisplayVersion")).unwrap_or_default();
            let mut fabricante = valor(&chave, &sub, w!("Publisher")).unwrap_or_default();
            if grupo == Grupo::Sites {
                // A versão é sempre "1.0", e no lugar do fabricante vem a pasta do navegador:
                // "Google\Chrome" vira "Google Chrome"
                versao.clear();
                fabricante = fabricante.replace('\\', " ");
            }
            programas.push(Programa { grupo, nome, versao, fabricante });
        }
    }
    programas
}

/// Se não é um programa, e sim um pacote de ajustes de compatibilidade que o Windows recebe
/// sozinho. Ele os registra com um código e ".sdb" no fim do nome interno.
fn ajuste_do_windows(chave: &str) -> bool {
    chave.to_lowercase().ends_with(".sdb")
}

/// Lê um texto do registro. `sub` e `nome` terminam em zero, como o Windows exige.
fn valor(chave: &Chave, sub: &[u16], nome: *const u16) -> Option<String> {
    let mut texto = [0u16; 1024];
    let mut bytes = size_of_val(&texto) as u32;
    let resposta = unsafe {
        RegGetValueW(
            chave.0, sub.as_ptr(), nome, RRF_RT_REG_SZ,
            ptr::null_mut(), texto.as_mut_ptr() as _, &mut bytes,
        )
    };
    (resposta == 0).then(|| String::from_utf16_lossy(texto.split(|&c| c == 0).next().unwrap()))
}

fn numero(chave: &Chave, sub: &[u16], nome: *const u16) -> Option<u32> {
    let (mut numero, mut bytes) = (0u32, 4u32);
    let resposta = unsafe {
        RegGetValueW(
            chave.0, sub.as_ptr(), nome, RRF_RT_REG_DWORD,
            ptr::null_mut(), &mut numero as *mut _ as _, &mut bytes,
        )
    };
    (resposta == 0).then_some(numero)
}

/// `chave` é o nome da chave do programa no registro e `desinstalar`, o comando que o remove.
/// O Windows não diz o tipo de cada um: na dúvida, é um programa, que fica no grupo mais lido.
fn grupo(chave: &str, nome: &str, desinstalar: &str) -> Grupo {
    const PISTAS: [&str; 14] = [
        "microsoft visual c++", "redistributable", "redistribuível", "runtime", "run time", ".net framework",
        "webview2", "directx", "physx", "chipset", "windows sdk", "windows software development kit",
        "epic online services", "maintenance service",
    ];
    if chave.starts_with("Steam App ") {
        return Grupo::Steam;
    }
    // Um site salvo como aplicativo no Chrome (ou em outro navegador feito a partir dele): só
    // eles se desinstalam assim. Não se baixam: basta abrir o site de novo.
    if desinstalar.contains("--uninstall-app-id") {
        return Grupo::Sites;
    }
    let nome = nome.to_lowercase();
    // Um driver traz o fabricante antes; "Driver Booster", por exemplo, é um programa
    let driver = nome.split_whitespace().skip(1).any(|p| p == "driver" || p == "drivers");
    if driver || PISTAS.iter().any(|pista| nome.contains(pista)) { Grupo::Componentes } else { Grupo::Programas }
}

/// Os jogos instalados pela Epic Games: ela guarda um arquivo em JSON para cada um.
fn da_epic(pasta: &Path) -> Vec<Programa> {
    fs::read_dir(pasta)
        .into_iter()
        .flatten()
        .flatten()
        .map(|item| item.path())
        .filter(|arquivo| arquivo.extension().is_some_and(|e| e == "item"))
        .filter_map(|arquivo| fs::read_to_string(arquivo).ok())
        .filter(|json| {
            // Os pacotes extras de um jogo não são outro jogo
            let tipos = json.split_once("\"AppCategories\"").and_then(|(_, resto)| resto.split(']').next());
            !tipos.is_some_and(|tipos| tipos.contains("\"addons\""))
        })
        .filter_map(|json| texto_do_json(&json, "DisplayName"))
        .map(|nome| Programa { grupo: Grupo::Epic, nome, versao: String::new(), fabricante: String::new() })
        .collect()
}

/// O primeiro texto com esse nome no JSON.
fn texto_do_json(json: &str, nome: &str) -> Option<String> {
    let (_, resto) = json.split_once(&format!("\"{nome}\""))?;
    let mut letras = resto.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.chars();
    let mut texto = vec![]; // em UTF-16, como os códigos \u do JSON
    loop {
        let letra = match letras.next()? {
            '"' => return Some(String::from_utf16_lossy(&texto)),
            '\\' => match letras.next()? {
                'u' => {
                    let codigo: String = letras.by_ref().take(4).collect();
                    texto.push(u16::from_str_radix(&codigo, 16).ok()?);
                    continue;
                }
                'n' | 'r' | 't' | 'b' | 'f' => ' ',
                outra => outra,
            },
            outra => outra,
        };
        texto.extend_from_slice(letra.encode_utf16(&mut [0; 2]));
    }
}

/// Limpa os textos, tira os repetidos e põe em ordem alfabética.
fn arrumar(programas: Vec<Programa>) -> Vec<Programa> {
    let limpar = |texto: &str| texto.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut lista: Vec<Programa> = programas
        .iter()
        .map(|p| {
            let versao = limpar(&p.versao).trim_start_matches(['v', 'V']).to_string();
            let nome = sem_versao(&limpar(&p.nome), &versao);
            Programa { grupo: p.grupo, nome, versao, fabricante: limpar(&p.fabricante) }
        })
        .filter(|p| !p.nome.is_empty())
        .collect();
    lista.sort_by_cached_key(|p| (p.nome.to_lowercase(), p.versao.clone(), p.fabricante.clone()));
    lista.dedup();
    lista
}

/// Muitos repetem a versão no fim do nome, e ela já tem a própria coluna:
/// "DJI Assistant version V2.1" -> "DJI Assistant"
/// Também antes de um parêntese no fim: "DBeaver 26.2 (current user)" -> "DBeaver (current user)"
fn sem_versao(nome: &str, versao: &str) -> String {
    if let Some((antes, parentese)) = nome.rsplit_once(" (").filter(|_| nome.ends_with(')')) {
        let limpo = sem_versao(antes, versao);
        if limpo != antes {
            return format!("{limpo} ({parentese}");
        }
    }
    let Some((inicio, fim)) = nome.rsplit_once(' ') else { return nome.into() };
    let numero = fim.trim_start_matches(['v', 'V']);
    // Bate se um é o começo do outro, parte por parte: "12.0" bate com "12.0.1", mas
    // "3.14.10" não bate com "3.14.10150.0"
    let comeca = |longo: &str, curto: &str| !curto.is_empty() && (longo == curto || longo.starts_with(&format!("{curto}.")));
    // "FL Studio 2026" fica inteiro: sem ponto, o número costuma ser do nome
    if !numero.contains('.') || !(comeca(versao, numero) || comeca(numero, versao)) {
        return nome.into();
    }
    let inicio = inicio.trim_end_matches([' ', '-']);
    match inicio.rsplit_once(' ') {
        Some((antes, palavra)) if ["version", "versão", "v"].contains(&palavra.to_lowercase().as_str()) => antes.into(),
        _ => inicio.into(),
    }
}

/// Para um nome não ser lido como parte do código da página
fn escapar(texto: &str) -> String {
    texto.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Um grupo da página: o título, a explicação e a tabela. Vazio, não aparece.
fn secao(lista: &[Programa], grupo: Grupo, titulo: &str, explicacao: &str) -> String {
    let itens: Vec<&Programa> = lista.iter().filter(|p| p.grupo == grupo).collect();
    if itens.is_empty() {
        return String::new();
    }
    // Se nenhum diz a versão, como na Steam, a coluna dela não existe. O mesmo para o fabricante.
    let versao = itens.iter().any(|p| !p.versao.is_empty());
    let fabricante = itens.iter().any(|p| !p.fabricante.is_empty());
    // O HTML dispensa fechar as linhas e as colunas: a página fica bem menor
    // A página põe a lupa de pesquisar só na tabela dos programas
    let mut tabela = String::from(if grupo == Grupo::Programas { "<table id=programas>\n" } else { "<table>\n" });
    if versao || fabricante {
        tabela += "<tr><th>Nome";
        tabela += if versao { "<th>Versão" } else { "" };
        // Nos sites, no lugar do fabricante vem o navegador em que foram salvos
        tabela += match (fabricante, grupo) {
            (false, _) => "",
            (true, Grupo::Sites) => "<th>Navegador",
            (true, _) => "<th>Fabricante",
        };
        tabela += "\n";
    }
    for p in &itens {
        tabela += &format!("<tr><td>{}", escapar(&p.nome));
        if versao {
            tabela += &format!("<td class=v>{}", escapar(&p.versao));
        }
        if fabricante {
            tabela += &format!("<td>{}", escapar(&p.fabricante));
        }
        tabela += "\n";
    }
    tabela += "</table>\n";
    let mut topo = format!("<h2>{titulo} <i>{}</i></h2>", itens.len());
    if !explicacao.is_empty() {
        topo += &format!("<p>{explicacao}</p>");
    }
    if grupo != Grupo::Componentes {
        return format!("{topo}\n{tabela}");
    }
    // Fechados até clicar: quase ninguém precisa deles
    const SETA: &str = r#"<svg viewBox="0 0 20 20" width="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m7.5 5 5 5-5 5"/></svg>"#;
    format!("<details class=painel>\n<summary>{SETA}<div>{topo}</div></summary>\n{tabela}</details>\n")
}

/// A página que vai na pasta do backup. Serve para quem formata e para o dono do PC. É um
/// arquivo só, que abre em qualquer navegador, sem internet. `data` é como "2026-12-20".
pub fn pagina(nome: &str, data: &str, lista: &[Programa]) -> String {
    let data = data.split('-').rev().collect::<Vec<_>>().join("/");
    let grupos = [
        secao(lista, Grupo::Programas, "Programas", ""),
        secao(lista, Grupo::Steam, "Da Steam", "Instale a Steam e entre na conta para baixar de novo."),
        secao(lista, Grupo::Epic, "Da Epic Games", "Instale a Epic Games e entre na conta para baixar de novo."),
        secao(
            lista, Grupo::Sites, "Sites salvos como aplicativos",
            "Não precisa baixar: é só abrir o site no navegador e, se quiser, salvar como aplicativo de novo.",
        ),
        secao(
            lista, Grupo::Componentes, "Componentes e drivers",
            "A maioria volta sozinha, pelo Windows ou junto com os programas. Consulte só se algo não funcionar depois de formatar.",
        ),
    ];
    // Os grupos por último: assim, nada do nome de um programa é trocado por engano
    include_str!("lista.html")
        .replace("{{nome}}", &escapar(nome))
        .replace("{{data}}", &data)
        .replace("{{grupos}}", &grupos.concat())
}

#[cfg(test)]
mod testes {
    use super::*;

    fn programa(grupo: Grupo, nome: &str, versao: &str, fabricante: &str) -> Programa {
        Programa { grupo, nome: nome.into(), versao: versao.into(), fabricante: fabricante.into() }
    }

    #[test]
    fn separa_em_grupos_so_o_que_tem_certeza() {
        const DESINSTALAR: &str = r#""C:\Program Files\Exemplo\uninstall.exe" /S"#;
        assert_eq!(grupo("Steam App 620", "Portal 2", ""), Grupo::Steam);
        assert_eq!(grupo("Steam App 1", "Driver Simulator Runtime", ""), Grupo::Steam); // a loja vale mais que o nome
        // Sites salvos como aplicativos: o comando de remover é do navegador, com o código do app
        let site = r#""C:\Program Files\Google\Chrome\Application\chrome_proxy.exe" --profile-directory=Default --uninstall-app-id=aghbiahbpaijignceidepookljebhfak"#;
        assert_eq!(grupo("2d7c4f0a9b1e", "WhatsApp Web", site), Grupo::Sites);
        assert_eq!(grupo("{ABC}", "Planilhas Runtime", site), Grupo::Sites); // vale mais que o nome
        // O próprio Chrome e programas que se removem pelo Chrome continuam onde estavam
        let chrome = r#""C:\Program Files\Google\Chrome\Application\159.0\Installer\setup.exe" --uninstall --channel=stable"#;
        assert_eq!(grupo("Google Chrome", "Google Chrome", chrome), Grupo::Programas);
        assert_eq!(grupo("{ABC}", "VLC media player", DESINSTALAR), Grupo::Programas);
        for nome in [
            "Microsoft Visual C++ 2013 Redistributable (x64) - 12.0.40664",
            "NVIDIA Driver de gráficos 621.01",
            "Realtek Ethernet Controller Driver",
            "AMD Chipset Software",
            "Epic Online Services",
            "Mozilla Maintenance Service",
            "Microsoft Windows Desktop Runtime - 8.0.1 (x64)",
            "Windows Software Development Kit - Windows 10.0.26100.9457",
        ] {
            assert_eq!(grupo("{ABC}", nome, DESINSTALAR), Grupo::Componentes, "{nome}");
        }
        // Na dúvida, é um programa
        for nome in ["VLC media player", "Driver Booster 11", "Battlefield 1", "Microsoft Visual Studio Code (User)"] {
            assert_eq!(grupo("{ABC}", nome, DESINSTALAR), Grupo::Programas, "{nome}");
        }
    }

    #[test]
    fn arruma_em_ordem_sem_repetir_e_sem_a_versao_no_nome() {
        use Grupo::*;
        let lista = arrumar(vec![
            programa(Programas, "VLC", "3.0", "VideoLAN"),
            programa(Programas, "7-Zip 24.08", "24.08", "Igor Pavlov"),
            programa(Programas, "  adobe\r\nReader ", "", ""),
            programa(Programas, "VLC", "3.0", "VideoLAN"), // o registro às vezes repete
            programa(Programas, "   ", "1.0", "Ninguém"),
            programa(Programas, "DJI Assistant version V2.1.42.0", "V2.1.42.0", "DJI"),
            programa(Componentes, "Visual C++ (x64) - 12.0.40664", "12.0.40664.0", "Microsoft"),
            programa(Programas, "FL Studio 2026", "2026", "Image-Line"), // aqui o número é do nome
        ]);
        assert_eq!(lista, [
            programa(Programas, "7-Zip", "24.08", "Igor Pavlov"),
            programa(Programas, "adobe Reader", "", ""),
            programa(Programas, "DJI Assistant", "2.1.42.0", "DJI"),
            programa(Programas, "FL Studio 2026", "2026", "Image-Line"),
            programa(Componentes, "Visual C++ (x64)", "12.0.40664.0", "Microsoft"),
            programa(Programas, "VLC", "3.0", "VideoLAN"),
        ]);
    }

    #[test]
    fn tira_a_versao_de_antes_de_um_parentese_no_fim() {
        let casos = [
            ("DBeaver 26.2.3 (current user)", "26.2.3", "DBeaver (current user)"),
            ("Java(TM) SE Development Kit 25.0.5.0.2 (64-bit)", "25.0.5.0", "Java(TM) SE Development Kit (64-bit)"),
            ("Editor v1.2 (x64) (Beta)", "1.2", "Editor (x64) (Beta)"),
            // O número não bate com a versão: fica inteiro
            ("Python 3.12.0 (64-bit)", "3.12.150.0", "Python 3.12.0 (64-bit)"),
            ("Python 3.14.10 (64-bit)", "3.14.10150.0", "Python 3.14.10 (64-bit)"),
            ("Python 3.14.10", "3.14.10150.0", "Python 3.14.10"),
            ("IntelliJ IDEA 2026.2.3 (User)", "262.10968.63", "IntelliJ IDEA 2026.2.3 (User)"),
            // Sem número antes do parêntese, ou parêntese que não está no fim
            ("Microsoft Visual Studio Code (User)", "1.99.0", "Microsoft Visual Studio Code (User)"),
            ("Visual C++ (x64) - 12.0.40664", "12.0.40664.0", "Visual C++ (x64)"),
            ("Programa (1.2)", "1.2", "Programa (1.2)"),
            ("(1.2)", "1.2", "(1.2)"),
        ];
        for (nome, versao, esperado) in casos {
            assert_eq!(sem_versao(nome, versao), esperado, "{nome}");
        }
    }

    #[test]
    fn le_os_jogos_que_a_epic_anota_por_conta_propria() {
        let pasta = std::env::temp_dir().join(format!("backupper-epic-{}", std::process::id()));
        std::fs::create_dir_all(&pasta).unwrap();
        let gravar = |nome: &str, texto: &str| std::fs::write(pasta.join(nome), texto).unwrap();
        gravar("a.item", r#"{ "DisplayName": "Rocket \"League\"\u00ae", "AppCategories": ["public", "games"] }"#);
        gravar("b.item", r#"{ "DisplayName": "Pacote extra", "AppCategories": ["addons", "games"] }"#);
        gravar("c.item", "estragado");
        gravar("d.txt", r#"{ "DisplayName": "Outra coisa" }"#);
        let jogos = da_epic(&pasta);
        std::fs::remove_dir_all(&pasta).unwrap();
        assert_eq!(jogos, [programa(Grupo::Epic, "Rocket \"League\"®", "", "")]);
        assert!(da_epic(Path::new(r"Q:\nao existe")).is_empty());
    }

    #[test]
    fn esconde_so_os_ajustes_do_windows() {
        assert!(ajuste_do_windows("{22221111-1111-1111-1111-111111111111}.sdb"));
        assert!(ajuste_do_windows("{ABC}.SDB"));
        for chave in ["{22221111-1111-1111-1111-111111111111}", "SDB", "Editor SDB", "Leitor.sdb_is1", "Steam App 620", ""] {
            assert!(!ajuste_do_windows(chave), "{chave}");
        }
    }

    #[test]
    fn a_pagina_tem_os_grupos_e_so_as_colunas_usadas() {
        use Grupo::*;
        let pagina = pagina("PC-DA-SALA", "2026-12-20", &[
            programa(Programas, "Sem nada", "", ""),
            programa(Programas, "VLC", "3.0", "VideoLAN"),
            programa(Steam, "Portal 2", "", "Valve"),
            programa(Componentes, "DirectX", "9.0", ""),
            programa(Sites, "WhatsApp Web", "", "Google Chrome"),
        ]);
        assert!(pagina.starts_with("<!DOCTYPE html>"));
        assert!(pagina.contains("<p>PC-DA-SALA, em 20/12/2026</p>"));
        assert!(pagina.contains("os programas não foram copiados"));
        assert!(pagina.contains("Instale só o que você vai usar"));
        // O ícone do topo e o nome no rodapé levam à página do projeto
        assert_eq!(pagina.matches(r#"<a href="https://github.com/CaioC29/Backupper""#).count(), 2);
        let onde = |texto: &str| pagina.find(texto).unwrap_or_else(|| panic!("falta {texto}"));
        assert!(onde("<h2>Programas <i>2</i></h2>") < onde("<h2>Da Steam <i>1</i></h2>"));
        assert!(onde("<h2>Da Steam <i>1</i></h2>") < onde("<h2>Sites salvos como aplicativos <i>1</i></h2>"));
        assert!(onde("<h2>Sites salvos") < onde("<h2>Componentes e drivers <i>1</i></h2>"));
        // Nos sites, a coluna é do navegador, sem versão
        assert!(pagina.contains("<tr><th>Nome<th>Navegador\n<tr><td>WhatsApp Web<td>Google Chrome\n"));
        assert!(!pagina.contains("<h2>Da Epic"), "grupo vazio não aparece");
        // Os componentes ficam fechados
        assert!(onde("<details") < onde("<h2>Componentes") && onde("DirectX") < onde("</details>"));
        assert!(pagina.contains("<table id=programas>\n<tr><th>Nome<th>Versão<th>Fabricante\n<tr><td>Sem nada<td class=v><td>\n"));
        assert_eq!(pagina.matches("id=programas").count(), 1, "só a tabela dos programas tem a lupa");
        assert!(pagina.contains("<tr><td>VLC<td class=v>3.0<td>VideoLAN\n"));
        // A Steam não diz a versão: sem coluna vazia no meio
        assert!(pagina.contains("<tr><th>Nome<th>Fabricante\n<tr><td>Portal 2<td>Valve\n"));
        assert!(pagina.contains("<tr><th>Nome<th>Versão\n<tr><td>DirectX<td class=v>9.0\n"));
        assert!(!pagina.contains("{{"), "sobrou uma marca do modelo");
    }

    #[test]
    fn um_nome_estranho_nao_estraga_a_pagina() {
        let pagina = pagina("Ana & Cia", "2026-12-20", &[
            programa(Grupo::Programas, "<script>alert(1)</script>", "<b>", "R&D {{nome}}"),
        ]);
        assert!(pagina.contains("<p>Ana &amp; Cia, em"));
        assert!(pagina.contains("<td>&lt;script&gt;alert(1)&lt;/script&gt;<td class=v>&lt;b&gt;<td>R&amp;D {{nome}}\n"));
    }

    #[test]
    fn le_os_programas_deste_pc() {
        assert!(!instalados().unwrap().is_empty());
    }
}
