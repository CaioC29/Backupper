//! A cópia dos arquivos, em duas etapas: copiar tudo e depois reler o que foi gravado,
//! comparando com o original.
//!
//! Nada aqui altera ou apaga os arquivos do usuário, e cada backup vai para uma pasta
//! nova. Enquanto não termina, ela tem "(incompleto)" no nome: se a luz acabar no meio,
//! ninguém a confunde com um backup pronto.

use std::{
    env,
    fmt::Write as _,
    fs::{self, File, FileTimes, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN},
    System::{Power::*, SystemInformation::GetLocalTime},
};

use crate::{
    pastas::{Item, exato, percorrer},
    programas,
};

/// O maior arquivo que cabe num disco em FAT32, formato comum em pendrives
pub const LIMITE_FAT32: u64 = u32::MAX as u64;

/// Quantas letras cabem no nome escolhido pelo usuário
const MAIOR_NOME: usize = 50;

const INCOMPLETO: &str = " (incompleto)";

/// Quanto esperar por outro programa que esteja usando a pasta, para mudar o nome dela
const ESPERA_PELA_PASTA: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Origem {
    pub nome: String,
    pub caminho: PathBuf,
}

/// O que o usuário pediu para salvar, e onde.
pub struct Pedido<'a> {
    pub origens: &'a [Origem],
    /// A pasta do backup é criada aqui dentro
    pub raiz: &'a Path,
    /// O nome escolhido para o backup. Vazio: o do PC
    pub nome: &'a str,
    /// Se a lista de programas instalados vai junto
    pub lista: bool,
    /// Se o disco não aceita arquivos de mais de 4 GB
    pub fat32: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Etapa {
    Copiando,
    Conferindo,
}

/// O que a cópia conta para a tela enquanto trabalha.
pub enum Aviso<'a> {
    Andamento(Andamento<'a>),
    /// Terminou um arquivo: deu certo ou falhou, pelo motivo dado
    Arquivo { etapa: Etapa, caminho: &'a Path, bytes: u64, falha: Option<&'a str> },
}

/// Como está o backup neste instante.
pub struct Andamento<'a> {
    pub etapa: Etapa,
    /// Posição, na lista de origens, da pasta da vez
    pub pasta: usize,
    pub arquivo: &'a Path,
    /// Quanto deste arquivo já foi feito, e o tamanho dele
    pub bytes_do_arquivo: (u64, u64),
    /// Quanto desta pasta já foi feito nesta etapa
    pub bytes_da_pasta: u64,
}

#[derive(Debug)]
pub struct Falha {
    pub caminho: PathBuf,
    pub motivo: String,
}

/// O que houve com a lista de programas instalados
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lista {
    NaoPedida,
    Gravada,
    Falhou,
}

#[derive(Debug, PartialEq)]
pub enum Fim {
    /// Copiou e conferiu tudo (menos o que estiver em `falhas`)
    Conferido,
    /// Copiou tudo, mas o usuário pulou a conferência
    SemConferir,
    Cancelado,
    /// O disco de destino sumiu nesta etapa
    Desconectado(Etapa),
    /// Outro problema impediu de continuar
    Interrompido(String),
}

pub struct Resultado {
    /// A pasta do backup (None se nem deu para criá-la)
    pub destino: Option<PathBuf>,
    pub arquivos: u64,
    pub bytes: u64,
    /// Os que só existem no OneDrive, e os atalhos para outras pastas: não são copiados
    pub na_nuvem: Vec<PathBuf>,
    pub atalhos: Vec<PathBuf>,
    pub lista: Lista,
    pub falhas: Vec<Falha>,
    pub fim: Fim,
}

impl Resultado {
    /// Se a cópia chegou ao fim. Só então a pasta perde o "(incompleto)" do nome.
    pub fn terminou(&self) -> bool {
        matches!(self.fim, Fim::Conferido | Fim::SemConferir)
    }

    /// Se a cópia chegou ao fim, mas o Windows não deixou mudar o nome da pasta
    pub fn nome_preso(&self) -> bool {
        self.terminou() && self.destino.as_ref().is_some_and(|d| d.to_string_lossy().ends_with(INCOMPLETO))
    }
}

/// Um arquivo já copiado, à espera da conferência. Podem ser centenas de milhares: por isso,
/// guarda só a parte do caminho que é igual na origem e no destino.
struct Copiado {
    /// Posição, na lista de origens, da pasta dele
    pasta: usize,
    relativo: Box<Path>,
    bytes: u64,
    digital: u32,
}

enum Erro {
    Cancelado,
    Ler(io::Error),
    Gravar(io::Error),
}

/// Faz o backup numa pasta nova.
/// Ligar `parar` cancela a cópia ou, se ela já acabou, pula a conferência.
pub fn fazer_backup(
    pedido: &Pedido,
    parar: &AtomicBool,
    mut avisar: impl FnMut(Aviso),
) -> Resultado {
    let &Pedido { origens, raiz, nome, fat32, .. } = pedido;
    // Impede o PC de dormir no meio do backup
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let mut resultado = Resultado {
        destino: None, arquivos: 0, bytes: 0, na_nuvem: vec![], atalhos: vec![], lista: Lista::NaoPedida,
        falhas: vec![], fim: Fim::Conferido,
    };
    match criar_pasta(raiz, nome) {
        Err(erro) => {
            resultado.fim = Fim::Interrompido(format!("Não deu para criar a pasta do backup: {}", motivo(&erro)));
        }
        Ok(destino) => {
            resultado.destino = Some(destino.clone());
            // Logo no começo: fica salva mesmo que o backup pare no meio
            resultado.lista = match pedido.lista {
                false => Lista::NaoPedida,
                true if listar_programas(&destino, nome) => Lista::Gravada,
                true => Lista::Falhou,
            };
            let copiados = copiar_tudo(origens, &destino, fat32, parar, &mut avisar, &mut resultado);
            if resultado.fim == Fim::Conferido {
                conferir_tudo(&copiados, &destino, origens, parar, &mut avisar, &mut resultado);
            }
            finalizar(&destino, origens, &mut resultado);
        }
    }
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    resultado
}

pub fn nome_do_pc() -> String {
    env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

/// O nome escolhido pelo usuário, só com o que o Windows aceita numa pasta. Se não sobrar
/// nada, o nome do PC.
pub fn limpar_nome(nome: &str) -> String {
    let aceito = |c: char| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { ' ' } else { c };
    let limpo: String = nome.chars().map(aceito).collect();
    let junto = limpo.split_whitespace().collect::<Vec<_>>().join(" ");
    let nome: String = junto.chars().take(MAIOR_NOME).collect();
    if nome.is_empty() { nome_do_pc() } else { nome.trim_end().into() }
}

/// O nome da pasta do backup, sem a hora, que só é conhecida no começo da cópia
pub fn nome_da_pasta(nome: &str) -> String {
    format!("Backup {} {}", limpar_nome(nome), agora().0)
}

/// O mesmo, para o arquivo de quem salva só a lista de programas
pub fn nome_do_arquivo(nome: &str) -> String {
    format!("Programas de {} {}", limpar_nome(nome), agora().0)
}

/// Salva só a lista de programas, num arquivo solto dentro de `raiz`. Devolve o arquivo e
/// quantos programas há nele ou, se não deu, o motivo.
pub fn salvar_so_a_lista(raiz: &Path, nome: &str) -> Result<(PathBuf, usize), String> {
    let lista = programas::instalados().ok_or("o Windows não deixou ler os programas")?;
    let (data, hora) = agora();
    let pagina = programas::pagina(&limpar_nome(nome), &data, &lista);
    for tentativa in 1.. {
        let extra = if tentativa == 1 { String::new() } else { format!(" ({tentativa})") };
        let arquivo = raiz.join(format!("{} {hora}{extra}.html", nome_do_arquivo(nome)));
        // create_new: nunca grava por cima de um arquivo que já existe
        let mut saida = match OpenOptions::new().write(true).create_new(true).open(&arquivo) {
            Err(erro) if erro.kind() == io::ErrorKind::AlreadyExists => continue,
            outro => outro.map_err(|erro| motivo(&erro))?,
        };
        if let Err(erro) = saida.write_all(pagina.as_bytes()).and_then(|_| saida.sync_all()) {
            drop(saida);
            let _ = fs::remove_file(&arquivo); // foi criado agora mesmo, por nós
            return Err(motivo(&erro));
        }
        return Ok((arquivo, lista.len()));
    }
    unreachable!()
}

/// Grava a lista dos programas instalados. Devolve false se não deu, o que não para o backup.
fn listar_programas(destino: &Path, nome: &str) -> bool {
    programas::instalados().is_some_and(|lista| {
        let pagina = programas::pagina(&limpar_nome(nome), &agora().0, &lista);
        fs::write(destino.join("Programas instalados.html"), pagina).is_ok()
    })
}

/// Ex.: "D:\Backup PC-DA-SALA 19-12-2026 16h30 (incompleto)"
fn criar_pasta(raiz: &Path, nome: &str) -> io::Result<PathBuf> {
    let (inicio, hora) = (nome_da_pasta(nome), agora().1);
    for tentativa in 1.. {
        let extra = if tentativa == 1 { String::new() } else { format!(" ({tentativa})") };
        let nome = format!("{inicio} {hora}{extra}");
        if raiz.join(&nome).exists() {
            continue;
        }
        let pasta = raiz.join(nome + INCOMPLETO);
        match fs::create_dir(&pasta) {
            Err(erro) if erro.kind() == io::ErrorKind::AlreadyExists => continue,
            outro => return outro.map(|_| pasta),
        }
    }
    unreachable!()
}

/// A data e a hora, como aparecem no nome da pasta: dia, mês e ano, como no Brasil. Com
/// traço, porque o Windows não aceita a barra no nome. Ex.: ("21-12-2026", "16h30")
pub fn agora() -> (String, String) {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    (format!("{:02}-{:02}-{}", t.wDay, t.wMonth, t.wYear), format!("{:02}h{:02}", t.wHour, t.wMinute))
}

/// A data para ler, fora do nome de arquivos: "21-12-2026" vira "21/12/2026"
pub fn data_com_barras(data: &str) -> String {
    data.replace('-', "/")
}

// ---------------------------------------------------------------------------
// Etapa 1: copiar
// ---------------------------------------------------------------------------
fn copiar_tudo(
    origens: &[Origem],
    base: &Path,
    fat32: bool,
    parar: &AtomicBool,
    avisar: &mut impl FnMut(Aviso),
    resultado: &mut Resultado,
) -> Vec<Copiado> {
    let mut copiados = vec![];
    let mut bloco = vec![0u8; 1024 * 1024];

    for (i, origem) in origens.iter().enumerate() {
        let alvo_da_pasta = base.join(&origem.nome);
        let mut feitos = 0;
        percorrer(&origem.caminho, Some(base), |item| {
            if parar.load(Relaxed) {
                resultado.fim = Fim::Cancelado;
                return false;
            }
            let (caminho, dados) = match item {
                Item::NaNuvem(caminho) => {
                    resultado.na_nuvem.push(caminho);
                    return true;
                }
                Item::Atalho(caminho) => {
                    resultado.atalhos.push(caminho);
                    return true;
                }
                Item::Falha(caminho, erro) => {
                    falhar(caminho, motivo(&erro), Etapa::Copiando, resultado, avisar);
                    return true;
                }
                Item::Pasta(caminho) => {
                    // Cria também as pastas vazias
                    let alvo = alvo_da_pasta.join(caminho.strip_prefix(&origem.caminho).unwrap());
                    return match fs::create_dir_all(exato(&alvo)) {
                        Ok(()) => true,
                        Err(erro) => falha_ao_gravar(caminho, &erro, base, resultado, avisar),
                    };
                }
                Item::Arquivo(caminho, dados) => (caminho, dados),
            };

            let relativo = caminho.strip_prefix(&origem.caminho).unwrap();
            let alvo = alvo_da_pasta.join(relativo);
            let inicio = feitos;
            if fat32 && dados.len() > LIMITE_FAT32 {
                feitos = inicio + dados.len();
                let motivo = "tem mais de 4 GB, o limite do formato do disco (FAT32)".into();
                falhar(caminho, motivo, Etapa::Copiando, resultado, avisar);
                return true;
            }
            let mut andou = |n| {
                feitos += n;
                avisar(Aviso::Andamento(Andamento {
                    etapa: Etapa::Copiando,
                    pasta: i,
                    arquivo: &caminho,
                    bytes_do_arquivo: (feitos - inicio, dados.len()),
                    bytes_da_pasta: feitos,
                }));
            };
            andou(0); // mostra o nome antes de começar
            let copia = copiar_arquivo(&caminho, &alvo, &dados, &mut bloco, parar, andou);
            match copia {
                Ok(digital) => {
                    resultado.arquivos += 1;
                    let bytes = feitos - inicio;
                    resultado.bytes += bytes;
                    avisar(Aviso::Arquivo { etapa: Etapa::Copiando, caminho: &caminho, bytes, falha: None });
                    copiados.push(Copiado { pasta: i, relativo: relativo.into(), bytes, digital });
                    true
                }
                Err(Erro::Cancelado) => {
                    resultado.fim = Fim::Cancelado;
                    false
                }
                Err(Erro::Ler(erro)) => {
                    feitos = inicio + dados.len(); // para a barra não ficar para trás
                    falhar(caminho, motivo(&erro), Etapa::Copiando, resultado, avisar);
                    true
                }
                Err(Erro::Gravar(erro)) => {
                    feitos = inicio + dados.len();
                    falha_ao_gravar(caminho, &erro, base, resultado, avisar)
                }
            }
        });
        if resultado.fim != Fim::Conferido {
            break;
        }
    }
    copiados
}

/// Anota uma falha no resultado e avisa a tela.
fn falhar(
    caminho: PathBuf,
    motivo: String,
    etapa: Etapa,
    resultado: &mut Resultado,
    avisar: &mut impl FnMut(Aviso),
) {
    avisar(Aviso::Arquivo { etapa, caminho: &caminho, bytes: 0, falha: Some(&motivo) });
    resultado.falhas.push(Falha { caminho, motivo });
}

/// Anota a falha. Devolve false se não adianta continuar: o disco encheu ou sumiu.
fn falha_ao_gravar(
    caminho: PathBuf,
    erro: &io::Error,
    base: &Path,
    resultado: &mut Resultado,
    avisar: &mut impl FnMut(Aviso),
) -> bool {
    let fatal = match erro.raw_os_error() {
        Some(39 | 112) => Some(Fim::Interrompido("O disco de destino encheu".into())),
        _ if !base.exists() => Some(Fim::Desconectado(Etapa::Copiando)),
        _ => None,
    };
    falhar(caminho, format!("ao gravar: {}", motivo(erro)), Etapa::Copiando, resultado, avisar);
    let continuar = fatal.is_none();
    if let Some(fim) = fatal {
        resultado.fim = fim;
    }
    continuar
}

/// Copia um arquivo, mantendo as datas e atributos como "oculto", e devolve a impressão
/// digital (CRC-32) do que leu. Se algo der errado, não deixa um pedaço de arquivo para trás.
fn copiar_arquivo(
    origem: &Path,
    destino: &Path,
    dados: &Metadata,
    bloco: &mut [u8],
    parar: &AtomicBool,
    mut andou: impl FnMut(u64),
) -> Result<u32, Erro> {
    const OCULTO_OU_DE_SISTEMA: u32 = 0x2 | 0x4;

    let destino = &exato(destino);
    let mut entrada = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(exato(origem))
        .map_err(Erro::Ler)?;
    let mut saida = OpenOptions::new()
        .write(true)
        .create_new(true) // nunca grava por cima de um arquivo que já existe
        .attributes(dados.file_attributes() & OCULTO_OU_DE_SISTEMA)
        .open(destino)
        .map_err(Erro::Gravar)?;

    let mut copiar = || {
        let mut digital = crc32fast::Hasher::new();
        loop {
            if parar.load(Relaxed) {
                return Err(Erro::Cancelado);
            }
            let lidos = ler(&mut entrada, bloco).map_err(Erro::Ler)?;
            if lidos == 0 {
                return Ok(digital.finalize());
            }
            digital.update(&bloco[..lidos]);
            saida.write_all(&bloco[..lidos]).map_err(Erro::Gravar)?;
            andou(lidos as u64);
        }
    };
    let copia = copiar();
    if copia.is_ok() {
        let mut datas = FileTimes::new();
        if let Ok(data) = dados.modified() {
            datas = datas.set_modified(data);
        }
        if let Ok(data) = dados.created() {
            datas = datas.set_created(data);
        }
        let _ = saida.set_times(datas); // sem a data, o conteúdo continua certo
        // Só no fim: num pendrive em FAT32, não daria para apagar um pedaço "somente leitura"
        if dados.permissions().readonly()
            && let Ok(mut permissoes) = saida.metadata().map(|m| m.permissions())
        {
            permissoes.set_readonly(true);
            let _ = saida.set_permissions(permissoes);
        }
    }
    drop(saida);
    if copia.is_err() {
        let _ = fs::remove_file(destino); // foi criado agora mesmo, por nós
    }
    copia
}

fn ler(arquivo: &mut File, bloco: &mut [u8]) -> io::Result<usize> {
    loop {
        match arquivo.read(bloco) {
            Err(erro) if erro.kind() == io::ErrorKind::Interrupted => continue,
            outro => return outro,
        }
    }
}

// ---------------------------------------------------------------------------
// Etapa 2: conferir
// ---------------------------------------------------------------------------
fn conferir_tudo(
    copiados: &[Copiado],
    base: &Path,
    origens: &[Origem],
    parar: &AtomicBool,
    avisar: &mut impl FnMut(Aviso),
    resultado: &mut Resultado,
) {
    let mut memoria = vec![Pagina([0; 4096]); 256];
    let mut feitos = vec![0; origens.len()];
    for c in copiados {
        let origem = &origens[c.pasta];
        let destino = base.join(&origem.nome).join(&c.relativo);
        let inicio = feitos[c.pasta];
        let andou = |n| {
            feitos[c.pasta] += n;
            avisar(Aviso::Andamento(Andamento {
                etapa: Etapa::Conferindo,
                pasta: c.pasta,
                arquivo: &destino,
                bytes_do_arquivo: (feitos[c.pasta] - inicio, c.bytes),
                bytes_da_pasta: feitos[c.pasta],
            }));
        };
        let motivo = match digital_gravada(&destino, &mut memoria, parar, andou) {
            Err(Erro::Cancelado) => {
                resultado.fim = Fim::SemConferir;
                return;
            }
            Ok(digital) if digital == c.digital => {
                avisar(Aviso::Arquivo { etapa: Etapa::Conferindo, caminho: &destino, bytes: c.bytes, falha: None });
                continue;
            }
            Ok(_) => "a cópia saiu diferente do original".to_string(),
            // Sem o disco, todos os outros falhariam também, e a culpa não é deles
            Err(_) if !base.exists() => {
                resultado.fim = Fim::Desconectado(Etapa::Conferindo);
                return;
            }
            Err(Erro::Ler(erro) | Erro::Gravar(erro)) => {
                format!("não deu para conferir a cópia: {}", motivo(&erro))
            }
        };
        falhar(origem.caminho.join(&c.relativo), motivo, Etapa::Conferindo, resultado, avisar);
    }
}

/// Memória alinhada em 4096 bytes, exigência do Windows para ler direto do disco
#[derive(Clone)]
#[repr(align(4096))]
#[allow(dead_code)] // só é usada como bloco de bytes, em digital_gravada
struct Pagina([u8; 4096]);

/// Relê o arquivo direto do disco. Uma leitura comum poderia vir da memória do Windows e
/// não mostraria um defeito no pendrive.
fn digital_gravada(
    caminho: &Path,
    memoria: &mut [Pagina],
    parar: &AtomicBool,
    mut andou: impl FnMut(u64),
) -> Result<u32, Erro> {
    // Pagina é só um bloco de bytes: dá para ver todas como uma fatia única
    let bloco = unsafe { std::slice::from_raw_parts_mut(memoria.as_mut_ptr() as *mut u8, memoria.len() * 4096) };
    let caminho = &exato(caminho);
    let mut arquivo = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(caminho)
        .or_else(|_| File::open(caminho)) // alguns discos não aceitam a leitura direta
        .map_err(Erro::Ler)?;
    let mut digital = crc32fast::Hasher::new();
    loop {
        if parar.load(Relaxed) {
            return Err(Erro::Cancelado);
        }
        let lidos = ler(&mut arquivo, bloco).map_err(Erro::Ler)?;
        digital.update(&bloco[..lidos]);
        andou(lidos as u64);
        if lidos < bloco.len() {
            return Ok(digital.finalize());
        }
    }
}

// ---------------------------------------------------------------------------
// Fim
// ---------------------------------------------------------------------------
/// Grava o relatório e, se a cópia chegou ao fim, tira o "(incompleto)" do nome.
fn finalizar(destino: &Path, origens: &[Origem], resultado: &mut Resultado) {
    let _ = fs::write(destino.join("Relatório do backup.txt"), relatorio(origens, resultado));
    if resultado.terminou() {
        let nome = destino.file_name().unwrap().to_string_lossy();
        let pronto = destino.with_file_name(nome.trim_end_matches(INCOMPLETO));
        // O antivírus ou outro programa pode estar usando a pasta: espera um pouco por ele
        let inicio = Instant::now();
        while fs::rename(destino, &pronto).is_err() {
            if !destino.exists() {
                resultado.fim = Fim::Desconectado(Etapa::Conferindo);
                return;
            }
            if inicio.elapsed() > ESPERA_PELA_PASTA {
                return; // fica o nome antigo, e a tela explica
            }
            thread::sleep(Duration::from_millis(200));
        }
        resultado.destino = Some(pronto);
    }
}

fn relatorio(origens: &[Origem], resultado: &Resultado) -> String {
    let (data, hora) = agora();
    let data = data_com_barras(&data);
    let situacao = match &resultado.fim {
        Fim::Conferido => "cópia terminada e conferida",
        Fim::SemConferir => "cópia terminada, mas NÃO conferida",
        Fim::Cancelado => "CANCELADO antes do fim: faltam arquivos",
        Fim::Desconectado(Etapa::Copiando) => "INTERROMPIDO: o disco foi desconectado. Faltam arquivos",
        Fim::Desconectado(Etapa::Conferindo) => "INTERROMPIDO: o disco foi desconectado antes do fim da conferência",
        Fim::Interrompido(texto) => &format!("INTERROMPIDO: {texto}. Faltam arquivos"),
    };
    let mut t = format!("\u{feff}Relatório do Backupper {}\n\nPC: {}\nTerminado em: {data} {hora}\nSituação: {situacao}\n", env!("CARGO_PKG_VERSION"), nome_do_pc());
    let _ = writeln!(t, "Arquivos copiados: {} ({} bytes)", resultado.arquivos, resultado.bytes);
    let _ = writeln!(t, "Falhas: {}", resultado.falhas.len());
    if resultado.lista == Lista::Falhou {
        t += "Não deu para fazer a lista de programas instalados\n";
    }
    t += "\nPastas:\n";
    for origem in origens {
        let _ = writeln!(t, "  {}: {}", origem.nome, origem.caminho.display());
    }
    if !resultado.falhas.is_empty() {
        t += "\nO que falhou:\n";
        for falha in &resultado.falhas {
            let _ = writeln!(t, "  {}\n    {}", falha.caminho.display(), falha.motivo);
        }
    }
    if !resultado.atalhos.is_empty() {
        let _ = writeln!(t, "\nAtalhos para outras pastas (não foram copiados): {}", resultado.atalhos.len());
        for atalho in &resultado.atalhos {
            let leva = fs::read_link(exato(atalho)).map(|alvo| format!(", que leva a {}", alvo.display())).unwrap_or_default();
            let _ = writeln!(t, "  {}{leva}", atalho.display());
        }
    }
    if !resultado.na_nuvem.is_empty() {
        let _ = writeln!(t, "\nSó no OneDrive (não foram copiados, continuam na nuvem): {}", resultado.na_nuvem.len());
        for arquivo in &resultado.na_nuvem {
            let _ = writeln!(t, "  {}", arquivo.display());
        }
    }
    t.replace('\n', "\r\n")
}

/// Explica os erros mais comuns do Windows em palavras simples.
fn motivo(erro: &io::Error) -> String {
    match erro.raw_os_error() {
        Some(2 | 3) => "não foi encontrado (pode ter sido movido ou apagado)",
        Some(5) => "o Windows negou a permissão",
        Some(19) => "o disco está protegido contra gravação",
        Some(23 | 483 | 1117) => "o disco não conseguiu ler (pode estar com defeito)",
        Some(32 | 33) => "está aberto em outro programa",
        Some(39 | 112) => "o disco está cheio",
        Some(55 | 433 | 1167 | 1617) => "o disco foi desconectado",
        Some(225 | 226) => "o antivírus bloqueou",
        _ => return erro.to_string(),
    }
    .into()
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::{process::Command, time::SystemTime};

    fn pedido<'a>(origens: &'a [Origem], raiz: &'a Path) -> Pedido<'a> {
        Pedido { origens, raiz, nome: "", lista: true, fat32: false }
    }

    /// Pasta temporária, apagada no fim do teste
    struct Temp(PathBuf);
    impl Temp {
        fn nova(nome: &str) -> Self {
            let pasta = env::temp_dir().join(format!("backupper-{nome}-{}", std::process::id()));
            fs::create_dir_all(pasta.join("origem")).unwrap();
            fs::create_dir_all(pasta.join("destino")).unwrap();
            Temp(pasta)
        }
        fn origem(&self) -> PathBuf { self.0.join("origem") }
        fn rodar(&self, parar: &AtomicBool, mut avisar: impl FnMut(Andamento)) -> Resultado {
            let origens = [Origem { nome: "Documentos".into(), caminho: self.origem() }];
            fazer_backup(&pedido(&origens, &self.0.join("destino")), parar, |aviso| {
                if let Aviso::Andamento(andamento) = aviso {
                    avisar(andamento);
                }
            })
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn copia_tudo_e_confere() {
        let t = Temp::nova("tudo");
        let o = t.origem();
        fs::create_dir_all(o.join("ação/vazia")).unwrap();
        // Tamanhos em volta dos limites de bloco (4096 bytes e 1 MB), e um arquivo vazio
        for n in [0, 1, 4096, 4097, 1 << 20, (1 << 20) + 5] {
            fs::write(o.join(format!("ação/{n} 日本.bin")), (0..n).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
        }
        let antiga = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let oculto = OpenOptions::new().write(true).create_new(true).attributes(0x2 | 0x1).open(o.join("oculto.txt")).unwrap();
        oculto.set_times(FileTimes::new().set_modified(antiga).set_created(antiga)).unwrap();
        drop(oculto);

        let mut etapas = vec![];
        let r = t.rodar(&AtomicBool::new(false), |a| if etapas.last() != Some(&a.etapa) { etapas.push(a.etapa) });
        assert_eq!((r.fim, r.arquivos), (Fim::Conferido, 7));
        assert!(r.falhas.is_empty(), "{:?}", r.falhas);
        assert_eq!(etapas, [Etapa::Copiando, Etapa::Conferindo]);

        let destino = r.destino.unwrap();
        assert!(!destino.to_string_lossy().contains("incompleto"));
        assert!(destino.join("Relatório do backup.txt").exists());
        let d = destino.join("Documentos");
        assert!(d.join("ação/vazia").is_dir());
        for item in fs::read_dir(o.join("ação")).unwrap().flatten().filter(|i| i.path().is_file()) {
            assert!(fs::read(item.path()).unwrap() == fs::read(d.join("ação").join(item.file_name())).unwrap());
        }
        let dados = fs::metadata(d.join("oculto.txt")).unwrap();
        assert_eq!(dados.file_attributes() & 0x7, 0x3);
        assert_eq!((dados.modified().unwrap(), dados.created().unwrap()), (antiga, antiga));
    }

    #[test]
    fn arquivo_em_uso_vira_falha_e_o_resto_continua() {
        let t = Temp::nova("uso");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        fs::write(t.origem().join("z.txt"), "z").unwrap();
        let _preso = OpenOptions::new().read(true).share_mode(0).open(t.origem().join("a.txt")).unwrap();
        let r = t.rodar(&AtomicBool::new(false), |_| {});
        assert_eq!((r.arquivos, r.falhas.len()), (1, 1));
        assert_eq!(r.falhas[0].motivo, "está aberto em outro programa");
        let texto = fs::read_to_string(r.destino.unwrap().join("Relatório do backup.txt")).unwrap();
        assert!(texto.contains("a.txt") && texto.contains("Falhas: 1"));
    }

    #[test]
    fn nomes_que_terminam_em_ponto_sao_copiados() {
        let t = Temp::nova("ponto");
        // Com `\\?\`, o Windows aceita o nome como ele é. Sem isso, "nota." vira "nota"
        let exata = PathBuf::from(format!(r"\\?\{}", t.origem().display()));
        fs::create_dir(exata.join("pasta.")).unwrap();
        for nome in ["nota", "nota.", r"pasta.\dentro.txt"] {
            fs::write(exata.join(nome), format!("sou {nome}")).unwrap();
        }
        let r = t.rodar(&AtomicBool::new(false), |_| {});
        assert_eq!((r.arquivos, r.falhas.len()), (3, 0), "{:?}", r.falhas);
        let copia = PathBuf::from(format!(r"\\?\{}\Documentos", r.destino.unwrap().display()));
        for nome in ["nota", "nota.", r"pasta.\dentro.txt"] {
            assert_eq!(fs::read_to_string(copia.join(nome)).unwrap(), format!("sou {nome}"));
        }
    }

    /// Abre a lista de programas dentro da pasta do backup, como faria outro programa. Assim,
    /// o Windows não deixa mudar o nome da pasta.
    fn prender(destino: &Path) -> File {
        let pasta = fs::read_dir(destino).unwrap().next().unwrap().unwrap().path();
        File::open(pasta.join("Programas instalados.html")).unwrap()
    }

    #[test]
    fn espera_a_pasta_ficar_livre_para_tirar_o_incompleto() {
        let t = Temp::nova("solta");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        let mut preso = false;
        let r = t.rodar(&AtomicBool::new(false), |_| {
            if !std::mem::replace(&mut preso, true) {
                let arquivo = prender(&t.0.join("destino"));
                thread::spawn(move || {
                    thread::sleep(Duration::from_secs(1));
                    drop(arquivo);
                });
            }
        });
        assert!(!r.nome_preso());
        assert!(!r.destino.unwrap().to_string_lossy().contains(INCOMPLETO));
    }

    #[test]
    fn se_a_pasta_nao_ficar_livre_o_backup_continua_valendo() {
        let t = Temp::nova("presa");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        let mut arquivo = None;
        let r = t.rodar(&AtomicBool::new(false), |_| {
            arquivo.get_or_insert_with(|| prender(&t.0.join("destino")));
        });
        assert_eq!((&r.fim, r.falhas.len(), r.nome_preso()), (&Fim::Conferido, 0, true));
        assert!(r.destino.unwrap().is_dir());
    }

    #[test]
    fn cancelar_deixa_a_pasta_marcada_como_incompleta() {
        let t = Temp::nova("cancelar");
        // Somente leitura, porque em FAT32 o Windows não apaga um arquivo assim
        let mut a = OpenOptions::new().write(true).create_new(true).attributes(0x1).open(t.origem().join("a.bin")).unwrap();
        a.write_all(&vec![7; 3 << 20]).unwrap();
        drop(a);
        let parar = AtomicBool::new(false);
        let r = t.rodar(&parar, |a| if a.bytes_da_pasta > 0 { parar.store(true, Relaxed) });
        assert_eq!((r.fim, r.arquivos), (Fim::Cancelado, 0));
        let destino = r.destino.unwrap();
        assert!(destino.to_string_lossy().ends_with(INCOMPLETO));
        assert!(!destino.join("Documentos/a.bin").exists(), "sobrou um pedaço de arquivo");
    }

    #[test]
    fn pular_a_conferencia_mantem_o_backup() {
        let t = Temp::nova("pular");
        fs::write(t.origem().join("a.bin"), vec![7; 3 << 20]).unwrap();
        let parar = AtomicBool::new(false);
        let r = t.rodar(&parar, |a| if a.etapa == Etapa::Conferindo { parar.store(true, Relaxed) });
        assert_eq!((r.fim, r.arquivos), (Fim::SemConferir, 1));
        assert!(r.destino.unwrap().join("Documentos/a.bin").exists());
    }

    #[test]
    fn a_conferencia_percebe_copia_estragada() {
        let t = Temp::nova("estragada");
        fs::write(t.origem().join("a.bin"), vec![7; 1000]).unwrap();
        fs::write(t.origem().join("b.bin"), vec![7; 1000]).unwrap();
        // Estraga a primeira cópia assim que a segunda começa
        let mut vistos = vec![];
        let destino = t.0.join("destino");
        let r = t.rodar(&AtomicBool::new(false), |a| {
            if a.etapa == Etapa::Copiando && !vistos.contains(&a.arquivo.to_path_buf()) {
                if let Some(nome) = vistos.first().and_then(|p: &PathBuf| p.file_name()) {
                    let base = fs::read_dir(&destino).unwrap().next().unwrap().unwrap().path();
                    fs::write(base.join("Documentos").join(nome), vec![8; 1000]).unwrap();
                }
                vistos.push(a.arquivo.to_path_buf());
            }
        });
        assert_eq!(r.falhas.len(), 1);
        assert_eq!(r.falhas[0].motivo, "a cópia saiu diferente do original");
    }

    #[test]
    fn a_conferencia_aponta_o_arquivo_certo_entre_nomes_iguais() {
        let t = Temp::nova("iguais");
        let origens = ["Documentos", "Imagens", "Fotos"].map(|nome| Origem { nome: nome.into(), caminho: t.origem().join(nome) });
        for origem in &origens {
            fs::create_dir_all(origem.caminho.join("sub")).unwrap();
            for nome in ["foto.jpg", r"sub\foto.jpg"] {
                fs::write(origem.caminho.join(nome), format!("{} {nome}", origem.nome)).unwrap();
            }
        }
        // Com tudo copiado, estraga uma cópia só, sem mudar o tamanho dela
        let (destino, mut estragou, mut conferidos) = (t.0.join("destino"), false, vec![]);
        let r = fazer_backup(&pedido(&origens, &destino), &AtomicBool::new(false), |aviso| match aviso {
            Aviso::Andamento(a) if a.etapa == Etapa::Conferindo && !std::mem::replace(&mut estragou, true) => {
                let base = fs::read_dir(&destino).unwrap().next().unwrap().unwrap().path();
                fs::write(base.join(r"Imagens\sub\foto.jpg"), r"imagens sub\foto.jpg").unwrap();
            }
            Aviso::Arquivo { etapa: Etapa::Conferindo, caminho, falha: None, .. } => conferidos.push(caminho.to_path_buf()),
            _ => {}
        });
        let falhas: Vec<_> = r.falhas.iter().map(|f| (f.caminho.clone(), f.motivo.as_str())).collect();
        assert_eq!(falhas, [(origens[1].caminho.join(r"sub\foto.jpg"), "a cópia saiu diferente do original")]);
        // Os outros cinco foram mesmo relidos no destino, cada um uma vez
        conferidos.sort();
        conferidos.dedup();
        assert_eq!(conferidos.len(), 5);
        assert!(conferidos.iter().all(|c| c.starts_with(&destino) && !c.ends_with(r"Imagens\sub\foto.jpg")));
    }

    /// Faz o papel de tirar o pendrive: some com o destino depois do primeiro arquivo da etapa
    fn rodar_e_sumir_com_o_disco(nome: &str, etapa_do_sumico: Etapa) -> Resultado {
        let t = Temp::nova(nome);
        for nome in ["a.txt", "b.txt", "c.txt"] {
            fs::write(t.origem().join(nome), nome).unwrap();
        }
        let origens = [Origem { nome: "Documentos".into(), caminho: t.origem() }];
        let destino = t.0.join("destino");
        let r = fazer_backup(&pedido(&origens, &destino), &AtomicBool::new(false), |aviso| {
            if matches!(aviso, Aviso::Arquivo { etapa, .. } if etapa == etapa_do_sumico) {
                let _ = fs::remove_dir_all(&destino);
            }
        });
        assert!(!destino.exists());
        r
    }

    #[test]
    fn disco_que_some_na_copia_interrompe_o_backup() {
        let r = rodar_e_sumir_com_o_disco("sumiu-copiando", Etapa::Copiando);
        assert_eq!((r.fim, r.arquivos), (Fim::Desconectado(Etapa::Copiando), 1));
    }

    #[test]
    fn disco_que_some_na_conferencia_interrompe_o_backup() {
        let r = rodar_e_sumir_com_o_disco("sumiu-conferindo", Etapa::Conferindo);
        assert_eq!((r.fim, r.arquivos), (Fim::Desconectado(Etapa::Conferindo), 3));
        assert!(r.falhas.is_empty(), "a culpa não é dos arquivos: {:?}", r.falhas);
    }

    #[test]
    fn explica_que_o_disco_foi_desconectado() {
        assert_eq!(motivo(&io::Error::from_raw_os_error(433)), "o disco foi desconectado");
    }

    #[test]
    fn avisa_cada_arquivo_nas_duas_etapas() {
        let t = Temp::nova("avisos");
        fs::write(t.origem().join("a.txt"), "abc").unwrap();
        fs::write(t.origem().join("preso.txt"), "x").unwrap();
        let _preso = OpenOptions::new().read(true).share_mode(0).open(t.origem().join("preso.txt")).unwrap();
        let origens = [Origem { nome: "Documentos".into(), caminho: t.origem() }];
        let mut vistos = vec![];
        fazer_backup(&pedido(&origens, &t.0.join("destino")), &AtomicBool::new(false), |aviso| {
            if let Aviso::Arquivo { etapa, caminho, bytes, falha } = aviso {
                let nome = caminho.file_name().unwrap().to_string_lossy().to_string();
                vistos.push((etapa, nome, bytes, falha.is_some()));
            }
        });
        assert_eq!(vistos, [
            (Etapa::Copiando, "a.txt".to_string(), 3, false),
            (Etapa::Copiando, "preso.txt".to_string(), 0, true),
            (Etapa::Conferindo, "a.txt".to_string(), 3, false),
        ]);
    }

    #[test]
    fn a_data_vem_com_dia_mes_e_ano() {
        let (data, hora) = agora();
        let partes: Vec<&str> = data.split('-').collect();
        assert_eq!(partes.iter().map(|p| p.len()).collect::<Vec<_>>(), [2, 2, 4], "{data}");
        assert!((1..=31).contains(&partes[0].parse::<u32>().unwrap()), "{data}");
        assert!((1..=12).contains(&partes[1].parse::<u32>().unwrap()), "{data}");
        assert_eq!(hora.len(), 5, "{hora}");
        assert_eq!(data_com_barras("21-12-2026"), "21/12/2026");
    }

    #[test]
    fn a_pasta_usa_o_nome_escolhido() {
        let t = Temp::nova("nome");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        let origens = [Origem { nome: "Documentos".into(), caminho: t.origem() }];
        let raiz = t.0.join("destino");
        let rodar = |nome| {
            fazer_backup(&Pedido { nome, ..pedido(&origens, &raiz) }, &AtomicBool::new(false), |_| {})
        };
        let destino = rodar(" Notebook: da Ana ").destino.unwrap();
        let pasta = destino.file_name().unwrap().to_string_lossy().to_string();
        assert!(pasta.starts_with(&format!("Backup Notebook da Ana {}", agora().0)), "{pasta}");
        // O relatório guarda o nome verdadeiro do PC
        let relatorio = fs::read_to_string(destino.join("Relatório do backup.txt")).unwrap();
        assert!(relatorio.contains(&format!("PC: {}", nome_do_pc())), "{relatorio}");
        assert!(relatorio.contains(&format!("Terminado em: {} ", data_com_barras(&agora().0))), "{relatorio}");
        // O mesmo nome, em seguida, vai para outra pasta
        assert_ne!(rodar("Notebook da Ana").destino.unwrap(), destino);
    }

    #[test]
    fn a_lista_de_programas_vai_junto_desde_o_comeco() {
        let t = Temp::nova("programas");
        fs::write(t.origem().join("a.bin"), vec![7; 3 << 20]).unwrap();
        // Mesmo cancelando no primeiro arquivo, ela já está lá
        let parar = AtomicBool::new(false);
        let r = t.rodar(&parar, |_| parar.store(true, Relaxed));
        assert_eq!((&r.fim, r.lista), (&Fim::Cancelado, Lista::Gravada));
        let lista = fs::read_to_string(r.destino.as_ref().unwrap().join("Programas instalados.html")).unwrap();
        assert!(lista.contains(&nome_do_pc()));
        // Se não der para fazer a lista, o relatório avisa
        assert!(!relatorio(&[], &r).contains("lista de programas"));
        assert!(relatorio(&[], &Resultado { lista: Lista::Falhou, ..r }).contains("lista de programas"));
    }

    #[test]
    fn sem_pedir_a_lista_ela_nao_e_feita() {
        let t = Temp::nova("sem-lista");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        let origens = [Origem { nome: "Documentos".into(), caminho: t.origem() }];
        let raiz = t.0.join("destino");
        let r = fazer_backup(&Pedido { lista: false, ..pedido(&origens, &raiz) }, &AtomicBool::new(false), |_| {});
        assert_eq!((&r.fim, r.lista), (&Fim::Conferido, Lista::NaoPedida));
        assert!(!r.destino.as_ref().unwrap().join("Programas instalados.html").exists());
        assert!(!relatorio(&[], &r).contains("lista de programas"));
    }

    #[test]
    fn so_a_lista_vira_um_arquivo_solto_e_nunca_grava_por_cima() {
        let t = Temp::nova("so-lista");
        let raiz = t.0.join("destino");
        let (arquivo, quantos) = salvar_so_a_lista(&raiz, "Notebook da Ana").unwrap();
        let (outro, _) = salvar_so_a_lista(&raiz, "Notebook da Ana").unwrap();
        assert_ne!(arquivo, outro);
        let nome = arquivo.file_name().unwrap().to_string_lossy().to_string();
        assert!(nome.starts_with(&format!("Programas de Notebook da Ana {}", agora().0)) && nome.ends_with(".html"), "{nome}");
        // O título da página é o nome que o usuário deu
        assert!(fs::read_to_string(&arquivo).unwrap().contains("<p>Notebook da Ana, em "));
        assert!(quantos > 0);
        // Nada que pareça um backup
        assert!(fs::read_dir(&raiz).unwrap().flatten().all(|i| i.path().is_file()));
        assert!(salvar_so_a_lista(&t.0.join("sumiu"), "").is_err());
    }

    #[test]
    fn o_nome_so_fica_com_o_que_o_windows_aceita() {
        assert_eq!(limpar_nome("Notebook da Ana"), "Notebook da Ana");
        assert_eq!(limpar_nome("  João / sala: \"PC\" <1>|?*\\ "), "João sala PC 1");
        assert_eq!(limpar_nome("um\tdois\n"), "um dois");
        for vazio in ["", "   ", "???"] {
            assert_eq!(limpar_nome(vazio), nome_do_pc());
        }
        assert_eq!(limpar_nome(&"ã".repeat(80)), "ã".repeat(MAIOR_NOME));
        assert_eq!(limpar_nome(&format!("{} b", "a".repeat(MAIOR_NOME - 1))), "a".repeat(MAIOR_NOME - 1));
    }

    #[test]
    fn o_relatorio_diz_o_que_nao_foi_copiado() {
        const SO_NA_NUVEM: u32 = 0x1000;
        let t = Temp::nova("pulados");
        let (o, fora) = (t.origem(), t.0.join("fora"));
        fs::write(o.join("a.txt"), "a").unwrap();
        OpenOptions::new().write(true).create_new(true).attributes(SO_NA_NUVEM).open(o.join("nuvem.txt")).unwrap();
        fs::create_dir(&fora).unwrap();
        fs::write(fora.join("importante.txt"), "x").unwrap();
        // "Minhas Músicas" é como os que o Windows põe em Documentos: existe em todo PC, e avisar assustaria à toa
        for nome in ["Jogos", "Minhas Músicas"] {
            let comando = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(o.join(nome)).arg(&fora).output();
            assert!(comando.unwrap().status.success());
        }
        let comando = Command::new("attrib").args(["+h", "+s"]).arg(o.join("Minhas Músicas")).arg("/l").status();
        assert!(comando.unwrap().success());

        let r = t.rodar(&AtomicBool::new(false), |_| {});
        assert_eq!((&r.fim, r.arquivos, r.falhas.len()), (&Fim::Conferido, 1, 0));
        assert_eq!((&r.na_nuvem, &r.atalhos), (&vec![o.join("nuvem.txt")], &vec![o.join("Jogos")]));
        let texto = fs::read_to_string(r.destino.unwrap().join("Relatório do backup.txt")).unwrap();
        assert!(texto.contains(&format!("  {}\r\n", o.join("nuvem.txt").display())), "{texto}");
        // Diz também aonde o atalho leva, para a pessoa saber o que falta salvar
        assert!(texto.contains(&format!("  {}, que leva a {}\r\n", o.join("Jogos").display(), fora.display())), "{texto}");
        assert!(!texto.contains("Minhas Músicas"), "{texto}");
    }

    #[test]
    fn destino_dentro_da_origem_nao_copia_a_si_mesmo() {
        let t = Temp::nova("dentro");
        fs::write(t.origem().join("a.txt"), "a").unwrap();
        let origens = [Origem { nome: "Downloads".into(), caminho: t.origem() }];
        let r = fazer_backup(&pedido(&origens, &t.origem()), &AtomicBool::new(false), |_| {});
        assert_eq!((r.fim, r.arquivos), (Fim::Conferido, 1));
    }

    #[test]
    fn caminhos_muito_longos_e_backups_seguidos() {
        let t = Temp::nova("longo");
        let fundo = (0..8).fold(t.origem(), |p, _| p.join("pasta com um nome bem comprido para passar do limite"));
        fs::create_dir_all(&fundo).unwrap();
        fs::write(fundo.join("fim.txt"), "cheguei").unwrap();
        assert!(fundo.as_os_str().len() > 260);
        let (a, b) = (t.rodar(&AtomicBool::new(false), |_| {}), t.rodar(&AtomicBool::new(false), |_| {}));
        assert_eq!((a.arquivos, b.arquivos, a.falhas.len() + b.falhas.len()), (1, 1, 0));
        assert_ne!(a.destino, b.destino);
    }
}
