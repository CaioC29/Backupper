//! As pastas do usuário: onde ficam e quanto ocupam.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirEntry, Metadata},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};

use windows_sys::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::GUID,
    w,
};

/// Nome na tela e o código que o Windows usa para cada pasta. A posição na lista é
/// também a do ícone (veja `Icones` em ui/janela.slint).
const PASTAS: [(&str, GUID); 6] = [
    ("Área de Trabalho", FOLDERID_Desktop),
    ("Documentos", FOLDERID_Documents),
    ("Downloads", FOLDERID_Downloads),
    ("Imagens", FOLDERID_Pictures),
    ("Vídeos", FOLDERID_Videos),
    ("Músicas", FOLDERID_Music),
];

/// A posição em PASTAS (que é a do ícone), o nome e o caminho das que existem neste PC
pub fn do_usuario() -> Vec<(usize, &'static str, PathBuf)> {
    let onde = |nome: &str, id| match pasta_de_teste() {
        Some(teste) => Some(teste.join(nome)),
        None => caminho(id),
    };
    PASTAS
        .iter()
        .enumerate()
        .filter_map(|(i, (nome, id))| Some((i, *nome, onde(nome, id)?)))
        .filter(|(_, _, caminho)| caminho.is_dir())
        .collect()
}

/// Abre uma pasta no Explorer, ou um endereço da internet no navegador.
pub fn abrir(alvo: impl AsRef<OsStr>) {
    let alvo: Vec<u16> = alvo.as_ref().encode_wide().chain([0]).collect();
    unsafe { ShellExecuteW(ptr::null_mut(), w!("open"), alvo.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL) };
}

/// Só existe quando compilado com `--features teste` (veja Cargo.toml)
pub fn pasta_de_teste() -> Option<PathBuf> {
    if cfg!(feature = "teste") { Some(std::env::var_os("BACKUPPER_TESTE")?.into()) } else { None }
}

/// Pergunta ao Windows onde a pasta está. Não dá para supor que é
/// C:\Users\Fulano\Documents: o OneDrive ou o próprio usuário podem tê-la movido.
fn caminho(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut texto = ptr::null_mut();
        let resultado = SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut texto);
        let caminho = (resultado == 0).then(|| {
            let tamanho = (0..).take_while(|&i| *texto.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(texto, tamanho)))
        });
        CoTaskMemFree(texto as _);
        caminho
    }
}

/// O caminho escrito de um jeito que faz o Windows aceitar cada nome como ele é. Sem isso,
/// ele ignora um ponto ou espaço no fim: ao pedir "nota.", viria "nota", que é outro arquivo.
pub fn exato(caminho: &Path) -> PathBuf {
    let Some(Component::Prefix(prefixo)) = caminho.components().next() else { return caminho.into() };
    let (inicio, pular) = match prefixo.kind() {
        Prefix::Disk(_) => (r"\\?\", 0),
        Prefix::UNC(..) => (r"\\?\UNC\", 2), // pasta da rede: entra no lugar do "\\" do começo
        _ => return caminho.into(),           // já está exato
    };
    let limpo: PathBuf = caminho.components().collect();
    let exato: Vec<u16> = inicio.encode_utf16().chain(limpo.as_os_str().encode_wide().skip(pular)).collect();
    OsString::from_wide(&exato).into()
}

/// O que `percorrer` encontra pelo caminho.
pub enum Item {
    Pasta(PathBuf),
    Arquivo(PathBuf, Metadata),
    /// Arquivo do OneDrive que só existe na nuvem: copiá-lo obrigaria a baixá-lo, e
    /// formatar o PC não o apaga
    NaNuvem(PathBuf),
    /// Leva a uma pasta ou arquivo de outro lugar (junção ou link)
    Atalho(PathBuf),
    Falha(PathBuf, io::Error),
}

/// Passa por tudo que há dentro da pasta. `ver` devolve false para parar no meio.
/// Atalhos de pasta (junções e links) não são seguidos: levariam a arquivos de outro lugar.
/// `menos` é uma pasta a ignorar: a do próprio backup, que pode estar dentro da `raiz`.
pub fn percorrer(raiz: &Path, menos: Option<&Path>, mut ver: impl FnMut(Item) -> bool) {
    let mut pendentes = vec![raiz.to_path_buf()];
    while let Some(pasta) = pendentes.pop() {
        let itens = match fs::read_dir(exato(&pasta)) {
            Ok(itens) => itens,
            Err(erro) => {
                if !ver(Item::Falha(pasta, erro)) {
                    return;
                }
                continue;
            }
        };
        if !ver(Item::Pasta(pasta.clone())) {
            return;
        }
        for item in itens {
            // No Windows, os dados já vêm na listagem: não é preciso abrir cada arquivo
            let achado = match item.and_then(|i| Ok((pasta.join(i.file_name()), i.metadata()?))) {
                Err(erro) => Item::Falha(pasta.clone(), erro),
                // Em Documentos, por exemplo, o Windows põe atalhos ocultos para Músicas e Imagens
                Ok((_, dados)) if dados.is_symlink() && do_windows(&dados) => continue,
                Ok((caminho, dados)) if dados.is_symlink() => Item::Atalho(caminho),
                Ok((caminho, dados)) if dados.is_dir() => {
                    if menos != Some(&caminho) {
                        pendentes.push(caminho);
                    }
                    continue;
                }
                Ok((caminho, dados)) if so_na_nuvem(&dados) => Item::NaNuvem(caminho),
                Ok((caminho, dados)) => Item::Arquivo(caminho, dados),
            };
            if !ver(achado) {
                return;
            }
        }
    }
}

// Atributos de arquivos e pastas
const OCULTO: u32 = 0x2;
const SISTEMA: u32 = 0x4;

/// Se foi o próprio Windows que criou: ele marca o que é dele como oculto e de sistema.
fn do_windows(dados: &Metadata) -> bool {
    dados.file_attributes() & (OCULTO | SISTEMA) == OCULTO | SISTEMA
}

fn so_na_nuvem(dados: &Metadata) -> bool {
    const OFFLINE: u32 = 0x1000;
    const BAIXAR_AO_ABRIR: u32 = 0x40_0000; // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    dados.file_attributes() & (OFFLINE | BAIXAR_AO_ABRIR) != 0
}

#[derive(Clone, Copy, Default)]
pub struct Medida {
    pub bytes: u64,
    /// Arquivos ou pastas que o Windows não deixou ler
    pub falhas: u32,
    /// Tamanho do maior arquivo (pendrives em FAT32 não aceitam mais de 4 GB)
    pub maior: u64,
}

/// Soma o tamanho de tudo que há na pasta. `avisar` recebe a soma parcial a cada pasta
/// lida, para a tela mostrar o número crescendo, e devolve false para desistir da medição.
pub fn medir(raiz: &Path, mut avisar: impl FnMut(Medida) -> bool) -> Option<Medida> {
    let mut medida = Medida::default();
    let mut continuar = true;
    percorrer(raiz, None, |item| {
        match item {
            Item::Pasta(_) => continuar = avisar(medida),
            Item::Arquivo(_, dados) => {
                medida.bytes += dados.len();
                medida.maior = medida.maior.max(dados.len());
            }
            Item::NaNuvem(_) | Item::Atalho(_) => {}
            Item::Falha(..) => medida.falhas += 1,
        }
        continuar
    });
    continuar.then_some(medida)
}

// ---------------------------------------------------------------------------
// Outras pastas, além das do usuário
// ---------------------------------------------------------------------------
/// O que pode ficar para trás ao formatar o PC de outra pessoa, sem ninguém saber que existe
pub struct Achados {
    pub pastas: Vec<PathBuf>,
    /// Os nomes das outras contas do PC. O Windows não deixa ler as pastas delas daqui
    pub outras_contas: Vec<String>,
}

pub fn procurar_outras() -> Achados {
    let (raiz, pessoa) = match pasta_de_teste() {
        Some(teste) => (teste.join("raiz"), teste.join(r"raiz\Users\Eu")),
        None => (disco_do_sistema().into(), std::env::var_os("USERPROFILE").unwrap_or_default().into()),
    };
    let mut pastas = na_raiz(&raiz);
    pastas.extend(soltas(&pessoa));
    pastas.extend(publica(&pessoa));
    Achados { pastas, outras_contas: outras_contas(&pessoa) }
}

/// Pastas na raiz do disco do Windows que não são do sistema nem de fabricantes.
fn na_raiz(raiz: &Path) -> Vec<PathBuf> {
    const IGNORAR: [&str; 24] = [
        "windows", "windows.old", "program files", "program files (x86)", "programdata", "users",
        "perflogs", "recovery", "documents and settings", "msocache", "config.msi", "inetpub", "esd",
        "intel", "amd", "nvidia", "msi", "dell", "hp", "swsetup", "drivers", "xboxgames",
        "windowsapps", "onedrivetemp",
    ];
    com_algo(a_vista(raiz, |nome| !nome.starts_with('$') && !IGNORAR.contains(&nome)))
}

/// As pastas soltas dentro da pasta da pessoa, como C:\Users\Ana\Projetos. As que começam com
/// ponto são configurações de programas. A do OneDrive aparece porque, se ele tiver parado de
/// sincronizar, há arquivos nela que só existem neste PC.
fn soltas(pessoa: &Path) -> Vec<PathBuf> {
    const IGNORAR: [&str; 6] =
        ["links", "favorites", "searches", "crossdevice", "intelgraphicsprofiles", "microsoftedgebackups"];
    com_algo(a_vista(pessoa, |nome| !nome.starts_with(['.', '$']) && !IGNORAR.contains(&nome)))
}

/// A Pasta Pública, que as contas do PC usam para trocar arquivos. Só se houver algo nela.
/// A Área de Trabalho dela fica oculta, mas o que está lá aparece na de todas as contas.
fn publica(pessoa: &Path) -> Option<PathBuf> {
    let pasta = pessoa.with_file_name("Public");
    let arquivo_solto = |item: DirEntry| {
        item.metadata().is_ok_and(|d| d.is_file() && d.file_attributes() & (OCULTO | SISTEMA) == 0)
    };
    let de_programa = |item: &DirEntry| {
        let nome = item.file_name().to_string_lossy().to_lowercase();
        nome.ends_with(".lnk") || nome.ends_with(".url")
    };
    let mut na_area_de_trabalho = fs::read_dir(pasta.join("Desktop")).into_iter().flatten().flatten();
    let em_uso = fs::read_dir(&pasta).ok()?.flatten().any(arquivo_solto)
        || na_area_de_trabalho.any(|item| !de_programa(&item) && conta_como_algo(&item))
        || !com_algo(a_vista(&pasta, |nome| nome != "xboxgamingapp")).is_empty();
    em_uso.then_some(pasta)
}

/// `pessoa` é a pasta de quem está usando o programa: as outras contas ficam ao lado dela.
fn outras_contas(pessoa: &Path) -> Vec<String> {
    let Some(contas) = pessoa.parent() else { return vec![] };
    let esta = chave(pessoa);
    // As demais são do próprio Windows ou de serviços, como bancos de dados
    a_vista(contas, |nome| {
        !nome.starts_with('.') && !nome.contains('$') && !nome.starts_with("default")
            && !["public", "wdagutilityaccount"].contains(&nome)
    })
    .into_iter()
    .filter(|conta| chave(conta) != esta)
    .map(|conta| nome_de(&conta))
    .collect()
}

/// As pastas que o Explorer mostra dentro desta, em ordem alfabética. `serve` recebe o nome
/// em minúsculas.
fn a_vista(pasta: &Path, serve: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut achadas: Vec<PathBuf> = fs::read_dir(pasta)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| serve(&item.file_name().to_string_lossy().to_lowercase()))
        .filter(|item| {
            item.metadata().is_ok_and(|d| {
                d.is_dir() && !d.is_symlink() && d.file_attributes() & (OCULTO | SISTEMA) == 0
            })
        })
        .map(|item| item.path())
        .collect();
    achadas.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    achadas
}

/// Tira as vazias.
fn com_algo(mut pastas: Vec<PathBuf>) -> Vec<PathBuf> {
    pastas.retain(|pasta| {
        fs::read_dir(exato(pasta)).is_ok_and(|itens| itens.flatten().any(|item| conta_como_algo(&item)))
    });
    pastas
}

/// O que o próprio Windows põe nas pastas não conta. É pelo nome, e não por estar escondido:
/// alguns vírus de pendrive escondem os arquivos da pessoa do mesmo jeito.
fn conta_como_algo(item: &DirEntry) -> bool {
    let nome = item.file_name().to_string_lossy().to_lowercase();
    !["desktop.ini", "thumbs.db"].contains(&nome.as_str())
        && item.metadata().is_ok_and(|d| !(d.is_symlink() && do_windows(&d)))
}

/// Ex.: "C:\"
fn disco_do_sistema() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\"
}

#[derive(Debug, PartialEq)]
pub enum Recusa {
    /// Posição, na lista, da pasta que é a mesma
    JaEsta(usize),
    Motivo(String),
}

/// Diz se a pasta `nova` pode entrar na lista, que traz a `chave` de cada uma.
pub fn aceitar(nova: &Path, lista: &[&Path]) -> Result<(), Recusa> {
    let recusar = |texto: &str| Err(Recusa::Motivo(texto.into()));
    let nova = chave(nova);
    if nova.components().all(|c| !matches!(c, Component::Normal(_))) {
        return recusar("Escolha uma pasta de dentro do disco, não o disco inteiro");
    }
    if std::env::var_os("SystemRoot").is_some_and(|w| nova.starts_with(chave(Path::new(&w)))) {
        return recusar("A pasta do Windows não precisa de backup: ela volta ao reinstalar");
    }
    match lista.iter().position(|outra| *outra == nova) {
        Some(i) => Err(Recusa::JaEsta(i)),
        None => Ok(()),
    }
}

/// Se a pasta `i` está dentro de outra que está marcada, devolve a posição desta: a de
/// dentro já vai junto, e copiá-la de novo seria um desperdício. A lista traz a `chave` de
/// cada pasta e se ela está marcada.
pub fn vai_junto_com(i: usize, lista: &[(&Path, bool)]) -> Option<usize> {
    let (pasta, _) = lista[i];
    (0..lista.len())
        .filter(|&j| lista[j].1 && lista[j].0 != pasta && pasta.starts_with(lista[j].0))
        .min_by_key(|&j| lista[j].0.components().count()) // a mais de fora
}

/// O caminho numa forma que dá para comparar: sem atalhos e sem diferença de maiúsculas.
pub fn chave(caminho: &Path) -> PathBuf {
    let real = fs::canonicalize(exato(caminho)).unwrap_or_else(|_| caminho.to_path_buf());
    let texto = real.to_string_lossy().to_lowercase();
    PathBuf::from(texto.strip_prefix(r"\\?\").map(String::from).unwrap_or(texto))
}

pub fn nome_de(pasta: &Path) -> String {
    pasta.file_name().unwrap_or(pasta.as_os_str()).to_string_lossy().into()
}

/// O nome da pasta ou, se já houver outra igual, "Nome (2)", "Nome (3)"...
/// No backup, cada pasta da lista vira uma pasta com esse nome.
pub fn nome_livre(pasta: &Path, usados: &[&str]) -> String {
    let nome = nome_de(pasta);
    let livre = |n: &String| !usados.iter().any(|u| u.to_lowercase() == n.to_lowercase());
    if livre(&nome) {
        return nome;
    }
    (2..).map(|i| format!("{nome} ({i})")).find(livre).unwrap()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_aceita_pastas_que_fazem_sentido() {
        let lista = [Path::new(r"q:\users\ana\pictures"), Path::new(r"q:\trabalho")];
        let testar = |p: &str| aceitar(Path::new(p), &lista);
        for boa in [r"Q:\Fotos", r"Q:\Trabalho 2", r"Q:\Users\Ana\Pictures\Screenshots", r"Q:\Users\Ana"] {
            assert_eq!(testar(boa), Ok(()), "{boa}");
        }
        assert_eq!(testar(r"Q:\TRABALHO\"), Err(Recusa::JaEsta(1)));
        for ruim in [r"Q:\", r"C:\Windows\System32", r"C:\"] {
            assert!(matches!(testar(ruim), Err(Recusa::Motivo(_))), "{ruim}");
        }
    }

    #[test]
    fn pasta_de_dentro_vai_junto_so_se_a_de_fora_estiver_marcada() {
        let (ana, imagens, prints) =
            (Path::new(r"q:\ana"), Path::new(r"q:\ana\imagens"), Path::new(r"q:\ana\imagens\prints"));
        let outra = Path::new(r"q:\ana\imagens 2"); // começa igual, mas é outra pasta
        let lista = |a, i, p| [(ana, a), (imagens, i), (prints, p), (outra, true)];
        assert_eq!(vai_junto_com(2, &lista(false, false, true)), None);
        assert_eq!(vai_junto_com(2, &lista(false, true, true)), Some(1));
        assert_eq!(vai_junto_com(2, &lista(true, true, false)), Some(0));
        assert_eq!(vai_junto_com(1, &lista(false, true, true)), None); // a de fora não depende da de dentro
        assert_eq!(vai_junto_com(3, &lista(false, true, true)), None);
    }

    #[test]
    fn nomes_repetidos_ganham_numero() {
        let usados = ["Documentos", "Trabalho", "Trabalho (2)"];
        assert_eq!(nome_livre(Path::new(r"D:\Fotos"), &usados), "Fotos");
        assert_eq!(nome_livre(Path::new(r"D:\trabalho"), &usados), "trabalho (3)");
    }

    #[test]
    fn o_caminho_exato_vale_no_disco_e_na_rede() {
        let exato = |caminho: &str| exato(Path::new(caminho)).to_string_lossy().into_owned();
        assert_eq!(exato(r"C:\"), r"\\?\C:\");
        assert_eq!(exato(r"C:\Ana/nota."), r"\\?\C:\Ana\nota.");
        assert_eq!(exato(r"\\servidor\ana\nota."), r"\\?\UNC\servidor\ana\nota.");
        for ja_exato in [r"\\?\C:\nota.", r"\\?\UNC\servidor\ana\nota."] {
            assert_eq!(exato(ja_exato), ja_exato);
        }
    }

    /// Uma pasta `Users` temporária, apagada no fim, com o que cada teste pedir
    struct Usuarios(PathBuf);
    impl Usuarios {
        fn novo(teste: &str, arquivos: &[&str]) -> Self {
            let pasta = std::env::temp_dir().join(format!("backupper-{teste}-{}", std::process::id()));
            for arquivo in arquivos {
                let arquivo = pasta.join(arquivo);
                fs::create_dir_all(arquivo.parent().unwrap()).unwrap();
                fs::write(arquivo, "x").unwrap();
            }
            Usuarios(pasta)
        }
        fn esconder(&self, item: &str) {
            self.marcar(&["+h"], item);
        }
        /// Como o Windows marca o que é dele, como o desktop.ini
        fn marcar_do_windows(&self, item: &str) {
            self.marcar(&["+h", "+s"], item);
        }
        fn marcar(&self, marcas: &[&str], item: &str) {
            // /l: num atalho, marca ele mesmo, e não a pasta para onde leva
            let comando = std::process::Command::new("attrib").args(marcas).arg(self.0.join(item)).arg("/l").status();
            assert!(comando.unwrap().success());
        }
    }
    impl Drop for Usuarios {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn mostra_as_pastas_soltas_da_pessoa_sem_as_do_sistema() {
        let u = Usuarios::novo("soltas", &[
            "Ana/Projetos/a.txt", "Ana/Saved Games/jogo.sav", "Ana/Contacts/desktop.ini", "Ana/.cache/a", "Ana/Links/a.lnk",
            "Ana/OneDrive/a.txt", "Ana/OneDrive - Empresa/a.txt", "Ana/AppData/a", "Ana/solto.txt",
        ]);
        fs::create_dir(u.0.join("Ana/Vazia")).unwrap();
        u.esconder("Ana/AppData");
        u.marcar_do_windows("Ana/Contacts/desktop.ini");
        let achadas: Vec<String> = soltas(&u.0.join("Ana")).iter().map(|p| nome_de(p)).collect();
        // O OneDrive aparece: se ele parou de sincronizar, há arquivos que só existem no PC
        assert_eq!(achadas, ["OneDrive", "OneDrive - Empresa", "Projetos", "Saved Games"]);
        assert!(soltas(&u.0.join("não existe")).is_empty());
    }

    #[test]
    fn mostra_pastas_com_ponto_no_fim_ou_com_tudo_escondido() {
        let u = Usuarios::novo("raras", &["Ana/Fotos/foto.jpg", "Ana/Só miniaturas/Thumbs.db", "Ana/Projetos/a.txt"]);
        u.marcar_do_windows("Ana/Fotos/foto.jpg"); // como fazem alguns vírus de pendrive
        u.marcar_do_windows("Ana/Só miniaturas/Thumbs.db");
        let com_ponto = u.0.join("Ana/Projetos.");
        fs::create_dir(exato(&com_ponto)).unwrap();
        fs::write(exato(&com_ponto.join("b.txt")), "x").unwrap();
        let achadas = soltas(&u.0.join("Ana"));
        assert_eq!(achadas.iter().map(|p| nome_de(p)).collect::<Vec<_>>(), ["Fotos", "Projetos", "Projetos."]);
        // Não são a mesma pasta: as duas podem ficar na lista
        assert_ne!(chave(&achadas[1]), chave(&achadas[2]));
        fs::remove_file(exato(&com_ponto.join("b.txt"))).unwrap();
        assert_eq!(soltas(&u.0.join("Ana")).len(), 2);
    }

    #[test]
    fn a_pasta_publica_so_aparece_se_estiver_em_uso() {
        let u = Usuarios::novo("publica", &[
            "Public/desktop.ini", "Public/Documents/desktop.ini", "Public/Desktop/Programa.lnk", "Public/XboxGamingApp/a",
        ]);
        for item in ["desktop.ini", "Documents/desktop.ini"] {
            u.marcar_do_windows(&format!("Public/{item}"));
        }
        u.esconder("Public/Desktop"); // só atalhos de programas
        let ana = u.0.join("Ana");
        assert_eq!(publica(&ana), None);
        fs::write(u.0.join("Public/Documents/receita.txt"), "x").unwrap();
        assert_eq!(publica(&ana), Some(u.0.join("Public")));
        fs::remove_file(u.0.join("Public/Documents/receita.txt")).unwrap();
        fs::write(u.0.join("Public/foto.jpg"), "x").unwrap(); // solto, fora de qualquer pasta
        assert_eq!(publica(&ana), Some(u.0.join("Public")));
        fs::remove_file(u.0.join("Public/foto.jpg")).unwrap();
        assert_eq!(publica(&ana), None);
        // Aparece na Área de Trabalho de todas as contas, mas fica aqui
        fs::write(u.0.join("Public/Desktop/Planilha.xlsx"), "x").unwrap();
        assert_eq!(publica(&ana), Some(u.0.join("Public")));
        assert_eq!(publica(Path::new("")), None);
    }

    #[test]
    fn encontra_as_outras_contas_do_pc() {
        let u = Usuarios::novo("contas", &[
            "Ana/a", "Maria/a", "joão/a", "Public/a", "Default/a", "defaultuser0/a", "DefaultAppPool/a",
            "MSSQL$SQLEXPRESS/a", ".NET v4.5/a", "desktop.ini",
        ]);
        u.esconder("Default");
        // A própria pessoa fica de fora, mesmo que o Windows diga o nome com outras maiúsculas
        assert_eq!(outras_contas(&u.0.join("ANA")), ["joão", "Maria"]);
    }

    #[test]
    fn a_medicao_pode_ser_interrompida() {
        assert!(medir(&std::env::temp_dir(), |_| false).is_none());
    }
}
