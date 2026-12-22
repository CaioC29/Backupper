//! Backupper: a janela do programa.
//!
//! A tela nunca espera o disco: o trabalho demorado roda em outras threads, que atualizam
//! o `Estado` e pedem para a tela se redesenhar (veja `redesenhar` e `mostrar`).

#![cfg_attr(not(test), windows_subsystem = "windows")] // sem a janela preta de console

mod barra;
mod copia;
mod discos;
mod pastas;
mod programas;
mod versoes;

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

use copia::{Andamento, Aviso, Etapa, Fim, Lista, Origem, Pedido, Resultado};
use discos::{Disco, Risco};
use pastas::{Medida, Recusa, nome_de};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
    },
};

use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

slint::include_modules!();

/// De quanto em quanto tempo a tela é atualizada durante os trabalhos longos
const INTERVALO: Duration = Duration::from_millis(150);
/// Quantos arquivos recentes a tela guarda durante o backup, e quantas falhas mostra junto
const MAXIMO_DE_RECENTES: usize = 40;
const FALHAS_NO_ANDAMENTO: usize = 3;
/// Posição do ícone de pasta comum em `Icones.lista` (ui/janela.slint)
const ICONE_DE_PASTA: i32 = 6;
/// Quantas falhas cabem na tela (o relatório tem todas)
const MAXIMO_DE_FALHAS: usize = 100;

/// De onde veio uma pasta da lista
#[derive(Clone, Copy, PartialEq)]
enum Grupo {
    /// Uma das seis do Windows
    Padrao,
    /// Foi o usuário que acrescentou, então ele também pode tirar da lista
    Adicionada,
    /// O programa achou em C:\ ou solta na pasta da pessoa. Fica no grupo "Outras pastas", que abre e fecha
    Encontrada,
}

struct Pasta {
    /// Não muda, ao contrário da posição na lista
    id: u32,
    nome: String,
    caminho: PathBuf,
    /// O caminho na forma usada para comparar com outros (veja pastas::chave)
    chave: PathBuf,
    /// Posição em `Icones.lista` (ui/janela.slint)
    icone: i32,
    grupo: Grupo,
    medida: Medida,
    pronta: bool,
    marcada: bool,
}

/// O backup em andamento ou recém-terminado
struct Backup {
    /// Posição de cada pasta na lista `Estado::pastas`, e o tamanho dela
    pastas: Vec<(usize, u64)>,
    nome_do_disco: String,
    etapa: Etapa,
    atual: usize,
    bytes_da_pasta: u64,
    arquivo: PathBuf,
    bytes_do_arquivo: (u64, u64),
    /// Arquivos prontos nesta etapa: quantos, e os últimos com o tamanho
    prontos: u64,
    recentes: VecDeque<(PathBuf, u64)>,
    /// Falhas até agora: quantas, e as últimas com o motivo
    falharam: u64,
    falhas: VecDeque<(PathBuf, String)>,
    /// Medições recentes de (quando, quantos bytes), para calcular a velocidade
    amostras: VecDeque<(Instant, u64)>,
    resultado: Option<Resultado>,
}

/// Quando o usuário quer só a lista de programas, sem copiar nenhuma pasta
#[derive(Default)]
enum SoALista {
    #[default]
    Nao,
    Salvando,
    /// O arquivo e quantos programas há nele, ou por que não deu
    Pronta(Result<(PathBuf, usize), String>),
}

#[derive(Default)]
struct Estado {
    pastas: Vec<Pasta>,
    proximo_id: u32,
    medindo: bool, // se já há uma thread medindo as pastas
    /// Se o grupo das pastas encontradas está aberto
    grupo_aberto: bool,
    /// O nome que o usuário deu ao backup. Vazio: o do PC
    nome: String,
    /// Por que a última pasta escolhida não entrou na lista
    recado: Option<String>,
    /// Os nomes das outras contas do PC, cujas pastas o Windows não deixa ler daqui
    outras_contas: Vec<String>,
    discos: Option<Vec<Disco>>, // None: ainda procurando
    letras: u32,                // discos que existiam na última busca
    destino: Option<char>,
    escolheu_destino: bool, // se foi o usuário, não trocamos por outra sugestão
    backup: Option<Backup>,
    /// Se o usuário desmarcou a lista de programas instalados
    sem_lista: bool,
    so_a_lista: SoALista,
}

impl Estado {
    fn acrescentar(&mut self, nome: String, caminho: PathBuf, icone: i32, grupo: Grupo, marcada: bool) {
        let id = self.proximo_id;
        self.proximo_id += 1;
        let chave = pastas::chave(&caminho);
        self.pastas.push(Pasta {
            id, nome, caminho, chave, icone, grupo, marcada, medida: Medida::default(), pronta: false,
        });
    }

    /// Põe na lista uma pasta fora das seis do Windows, se ela fizer sentido.
    fn adicionar(&mut self, caminho: PathBuf) {
        match pastas::aceitar(&caminho, &self.chaves()) {
            Ok(()) => {
                let usados: Vec<&str> = self.pastas.iter().map(|p| p.nome.as_str()).collect();
                let nome = pastas::nome_livre(&caminho, &usados);
                self.acrescentar(nome, caminho, ICONE_DE_PASTA, Grupo::Adicionada, true);
                if let Some(de_fora) = self.vai_junto_com(self.pastas.len() - 1) {
                    self.recado = Some(format!("Para salvar só uma parte, desmarque {}", self.pastas[de_fora].nome));
                }
            }
            Err(Recusa::JaEsta(i)) => {
                self.recado = Some(format!("{} já está na lista", self.pastas[i].nome));
                self.pastas[i].marcada = true;
                self.grupo_aberto |= self.pastas[i].grupo == Grupo::Encontrada; // para ele vê-la
            }
            Err(Recusa::Motivo(texto)) => self.recado = Some(texto),
        }
    }

    /// Atualiza o grupo das pastas encontradas, sem perder o que já foi marcado
    fn por_encontradas(&mut self, caminhos: Vec<PathBuf>) {
        self.pastas.retain(|p| p.grupo != Grupo::Encontrada || caminhos.contains(&p.caminho));
        for caminho in caminhos {
            if pastas::aceitar(&caminho, &self.chaves()).is_ok() {
                let usados: Vec<&str> = self.pastas.iter().map(|p| p.nome.as_str()).collect();
                let nome = pastas::nome_livre(&caminho, &usados);
                self.acrescentar(nome, caminho, ICONE_DE_PASTA, Grupo::Encontrada, false);
            }
        }
    }

    fn posicao(&self, id: i32) -> Option<usize> {
        self.pastas.iter().position(|p| p.id == id as u32)
    }

    /// Se a pasta aparece na tela (as encontradas somem com o grupo fechado)
    fn visivel(&self, pasta: &Pasta) -> bool {
        pasta.grupo != Grupo::Encontrada || self.grupo_aberto
    }

    fn chaves(&self) -> Vec<&Path> {
        self.pastas.iter().map(|p| p.chave.as_path()).collect()
    }

    /// A pasta marcada que contém a pasta `i`, se houver
    fn vai_junto_com(&self, i: usize) -> Option<usize> {
        let lista: Vec<_> = self.pastas.iter().map(|p| (p.chave.as_path(), p.marcada)).collect();
        pastas::vai_junto_com(i, &lista)
    }

    /// As pastas que serão copiadas: as marcadas, menos as que já vão junto com outra
    fn a_copiar(&self) -> Vec<(usize, &Pasta)> {
        self.pastas.iter().enumerate().filter(|(i, p)| p.marcada && self.vai_junto_com(*i).is_none()).collect()
    }

    /// Se só a lista de programas será salva, sem copiar nada
    fn quer_so_a_lista(&self) -> bool {
        !self.sem_lista && !self.pastas.iter().any(|p| p.marcada)
    }

    /// Se todas as que aparecem na tela serão salvas
    fn tudo_marcado(&self) -> bool {
        let salva = |(i, p): (usize, &Pasta)| p.marcada || !self.visivel(p) || self.vai_junto_com(i).is_some();
        self.pastas.iter().enumerate().all(salva)
    }

    /// Marca tudo o que aparece na tela ou, se já estiver marcado, desmarca tudo. Uma pasta
    /// do grupo fechado nunca é marcada assim: o usuário não veria que ela está indo.
    fn alternar_todas(&mut self) {
        let marcar = !self.tudo_marcado();
        let grupo_aberto = self.grupo_aberto;
        for pasta in &mut self.pastas {
            if !marcar || pasta.grupo != Grupo::Encontrada || grupo_aberto {
                pasta.marcada = marcar;
            }
        }
    }

    fn disco_de_destino(&self) -> Option<&Disco> {
        self.discos.as_ref()?.iter().find(|d| Some(d.letra) == self.destino)
    }
    fn risco(&self) -> Risco {
        self.disco_de_destino().map_or(Risco::Nenhum, |d| d.risco)
    }
    fn copiando(&self) -> bool {
        self.backup.as_ref().is_some_and(|b| b.resultado.is_none())
    }
}

type EstadoComum = Arc<Mutex<Estado>>;
type Fraca = slint::Weak<Janela>;

fn main() -> Result<(), slint::PlatformError> {
    let janela = Janela::new()?;
    let comum = EstadoComum::default();
    for (icone, nome, caminho) in pastas::do_usuario() {
        comum.lock().unwrap().acrescentar(nome.into(), caminho, icone as i32, Grupo::Padrao, true);
    }
    ajustar_a_tela(&janela);

    janela.set_versao(format!("v{}", versoes::atual()).into());
    janela.set_pastas(ModelRc::new(VecModel::<LinhaPasta>::default()));
    janela.set_encontradas(ModelRc::new(VecModel::<LinhaPasta>::default()));
    janela.set_outras_contas(ModelRc::new(VecModel::<SharedString>::default()));
    janela.set_discos(ModelRc::new(VecModel::<LinhaDisco>::default()));
    janela.set_andamento(ModelRc::new(VecModel::<LinhaAndamento>::default()));
    janela.set_arquivos(ModelRc::new(VecModel::<LinhaArquivo>::default()));
    janela.set_falhas(ModelRc::new(VecModel::<LinhaFalha>::default()));
    janela.set_avisos(ModelRc::new(VecModel::<LinhaRecado>::default()));
    janela.set_bom_saber(ModelRc::new(VecModel::<LinhaRecado>::default()));
    mostrar(&janela, &comum.lock().unwrap());

    // Liga cada ação da tela a uma mudança no Estado
    let ao_mudar = |mudar: fn(&mut Estado, i32)| {
        let (fraca, comum) = (janela.as_weak(), comum.clone());
        move |i: i32| {
            {
                let mut estado = comum.lock().unwrap();
                estado.recado = None;
                mudar(&mut estado, i);
                let janela = fraca.unwrap();
                janela.set_editando_nome(false); // clicou em outra coisa: o nome está pronto
                mostrar(&janela, &estado);
            }
            medir_pastas(&fraca, &comum);
        }
    };
    janela.on_alternar_pasta(ao_mudar(|estado, id| {
        // Se ela já vai junto com outra, o clique não muda nada: a linha explica o motivo
        if let Some(i) = estado.posicao(id).filter(|&i| estado.vai_junto_com(i).is_none()) {
            estado.pastas[i].marcada = !estado.pastas[i].marcada;
        }
    }));
    let alternar_todas = ao_mudar(|estado, _| estado.alternar_todas());
    janela.on_alternar_todas(move || alternar_todas(0));
    let alternar_lista = ao_mudar(|estado, _| estado.sem_lista = !estado.sem_lista);
    janela.on_alternar_lista(move || alternar_lista(0));
    janela.on_tirar_pasta(ao_mudar(|estado, id| {
        estado.pastas.retain(|p| p.id != id as u32 || p.grupo != Grupo::Adicionada);
    }));
    let alternar_grupo = ao_mudar(|estado, _| estado.grupo_aberto = !estado.grupo_aberto);
    janela.on_alternar_grupo(move || alternar_grupo(0));
    let e = comum.clone();
    janela.on_abrir_da_lista(move |id| {
        let estado = e.lock().unwrap();
        if let Some(i) = estado.posicao(id) {
            pastas::abrir(&estado.pastas[i].caminho);
        }
    });
    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.on_adicionar_pasta(move || escolher_pastas(&fraca, &e));

    janela.on_escolher_disco(ao_mudar(|estado, i| {
        estado.destino = estado.discos.as_ref().and_then(|d| d.get(i as usize)).map(|d| d.letra);
        estado.escolheu_destino = true;
    }));

    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.on_mudar_nome(move |nome| {
        let mut estado = e.lock().unwrap();
        estado.nome = nome.into();
        mostrar(&fraca.unwrap(), &estado);
    });

    let parar = Arc::new(AtomicBool::new(false));
    let (fraca, e, p) = (janela.as_weak(), comum.clone(), parar.clone());
    janela.on_comecar(move || comecar(&fraca, &e, &p));
    janela.on_parar(move || parar.store(true, Relaxed));

    let e = comum.clone();
    janela.on_abrir_pasta(move || {
        let estado = e.lock().unwrap();
        if let SoALista::Pronta(Ok((arquivo, _))) = &estado.so_a_lista {
            pastas::abrir(arquivo); // no navegador
        }
        if let Some(pasta) = estado.backup.as_ref().and_then(|b| b.resultado.as_ref()?.destino.as_ref()) {
            pastas::abrir(pasta);
        }
    });
    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.on_voltar(move || {
        {
            let mut estado = e.lock().unwrap();
            estado.backup = None;
            estado.so_a_lista = SoALista::Nao;
        }
        ler_em_segundo_plano(&fraca, &e); // os tamanhos e o espaço livre mudaram
    });

    // Fechar no meio deixaria o backup pela metade: primeiro é preciso cancelar
    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.window().on_close_requested(move || {
        if e.lock().unwrap().copiando() {
            fraca.unwrap().set_confirmando(true);
            return CloseRequestResponse::KeepWindowShown;
        }
        CloseRequestResponse::HideWindow
    });

    let vigia = Timer::default();
    let fraca = janela.as_weak();
    vigia.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        if let Some(janela) = fraca.upgrade() {
            barra::limpar_se_viu(janela.window());
        }
    });

    // Percebe quando um HD externo, pendrive ou cartão é ligado ou retirado. Fica em outra
    // thread porque um disco com defeito pode demorar para responder
    let (fraca, e) = (janela.as_weak(), comum.clone());
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(2));
            let antes = {
                let estado = e.lock().unwrap();
                (estado.backup.is_none() && estado.discos.is_some()).then_some(estado.letras)
            };
            if antes.is_some_and(|antes| antes != discos::letras()) {
                ler_discos(&fraca, &e);
            }
        }
    });

    // Procura uma versão nova sem atrasar a abertura. Sem internet, nada aparece
    let fraca = janela.as_weak();
    thread::spawn(move || {
        if let Some(nova) = versoes::procurar() {
            let _ = fraca.upgrade_in_event_loop(move |janela| janela.set_versao_nova(nova.into()));
        }
    });
    janela.on_baixar_versao_nova(|versao| versoes::abrir_pagina(&versao));

    ler_em_segundo_plano(&janela.as_weak(), &comum);
    janela.run()
}

/// Pede para a tela se redesenhar. Pode ser chamada de qualquer thread.
fn redesenhar(fraca: &Fraca, comum: &EstadoComum) {
    let comum = comum.clone();
    let _ = fraca.upgrade_in_event_loop(move |janela| mostrar(&janela, &comum.lock().unwrap()));
}

// ---------------------------------------------------------------------------
// Trabalhos em segundo plano
// ---------------------------------------------------------------------------
fn ler_em_segundo_plano(fraca: &Fraca, comum: &EstadoComum) {
    {
        let mut estado = comum.lock().unwrap();
        for pasta in &mut estado.pastas {
            (pasta.medida, pasta.pronta) = (Medida::default(), false);
        }
    }
    redesenhar(fraca, comum);
    let (fraca, comum) = (fraca.clone(), comum.clone());
    thread::spawn(move || {
        ler_discos(&fraca, &comum);
        medir_pastas(&fraca, &comum);
        let achados = pastas::procurar_outras();
        {
            let mut estado = comum.lock().unwrap();
            if estado.backup.is_none() {
                estado.por_encontradas(achados.pastas);
                estado.outras_contas = achados.outras_contas;
            }
        }
        redesenhar(&fraca, &comum);
    });
}

/// Abre a janela do Windows para escolher uma ou mais pastas. A tela continua funcionando
/// enquanto isso: o código depois do `await` só roda quando o usuário termina de escolher.
fn escolher_pastas(fraca: &Fraca, comum: &EstadoComum) {
    let janela = fraca.unwrap();
    let dialogo = rfd::AsyncFileDialog::new()
        .set_title("Escolha a pasta para salvar")
        .set_parent(&janela.window().window_handle())
        .pick_folders();
    janela.set_escolhendo(true);
    let (fraca, comum) = (fraca.clone(), comum.clone());
    let _ = slint::spawn_local(async move {
        let escolhidas = dialogo.await.unwrap_or_default();
        let Some(janela) = fraca.upgrade() else { return };
        janela.set_escolhendo(false);
        {
            let mut estado = comum.lock().unwrap();
            estado.recado = None;
            for pasta in escolhidas {
                estado.adicionar(pasta.path().to_path_buf());
            }
            mostrar(&janela, &estado);
        }
        medir_pastas(&fraca, &comum);
    });
}

/// Abre a janela no tamanho ideal ou, se a tela for pequena, no que couber, e no centro.
fn ajustar_a_tela(janela: &Janela) {
    const IDEAL: (f32, f32) = (580.0, 1044.0); // cabe tudo: três discos e o aviso de versão nova
    const BARRA_DE_TITULO: f32 = 40.0;
    let mut area = RECT::default();
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as _, 0) };
    let escala = unsafe { GetDpiForSystem() } as f32 / 96.0;
    if ok == 0 || escala <= 0.0 {
        return;
    }
    let (largura, altura) = ((area.right - area.left) as f32 / escala, (area.bottom - area.top) as f32 / escala);
    let tamanho = (IDEAL.0.min(largura), IDEAL.1.min(altura - BARRA_DE_TITULO));
    janela.window().set_size(slint::LogicalSize::new(tamanho.0, tamanho.1));
    janela.window().set_position(slint::PhysicalPosition::new(
        area.left + ((largura - tamanho.0) / 2.0 * escala) as i32,
        area.top + ((altura - BARRA_DE_TITULO - tamanho.1) / 2.0 * escala) as i32,
    ));
}

fn ler_discos(fraca: &Fraca, comum: &EstadoComum) {
    let letras = discos::letras();
    let discos = discos::listar(); // pode demorar, se um HD precisar "acordar"
    {
        let mut estado = comum.lock().unwrap();
        let destino_sumiu = !discos.iter().any(|d| Some(d.letra) == estado.destino);
        if destino_sumiu || !estado.escolheu_destino {
            estado.destino = discos::sugerir(&discos);
            estado.escolheu_destino = false;
        }
        estado.discos = Some(discos);
        estado.letras = letras;
    }
    redesenhar(fraca, comum);
}

/// Mede as pastas que faltam, em outra thread. É uma por vez de propósito: num HD antigo,
/// ler várias ao mesmo tempo é mais lento, porque a agulha fica pulando de um lado para o
/// outro. As marcadas vêm primeiro, e nada é medido durante um backup.
fn medir_pastas(fraca: &Fraca, comum: &EstadoComum) {
    if std::mem::replace(&mut comum.lock().unwrap().medindo, true) {
        return; // a thread que já está medindo chegará nas novas
    }
    let (fraca, comum) = (fraca.clone(), comum.clone());
    thread::spawn(move || {
        loop {
            let (id, caminho) = {
                let mut estado = comum.lock().unwrap();
                // As encontradas só são medidas quando o usuário abre o grupo
                let faltam = || estado.pastas.iter().filter(|p| !p.pronta && (p.marcada || estado.visivel(p)));
                let proxima = faltam().find(|p| p.marcada).or_else(|| faltam().next());
                match proxima {
                    Some(pasta) if estado.backup.is_none() => (pasta.id, pasta.caminho.clone()),
                    _ => {
                        estado.medindo = false;
                        return;
                    }
                }
            };
            // Guarda a medida e diz se ainda vale a pena continuar
            let guardar = |medida: Medida, pronta: bool| {
                let mut estado = comum.lock().unwrap();
                let parar = estado.backup.is_some();
                let Some(pasta) = estado.pastas.iter_mut().find(|p| p.id == id) else { return false };
                (pasta.medida, pasta.pronta) = (medida, pronta);
                drop(estado);
                redesenhar(&fraca, &comum);
                !parar
            };
            let mut ultimo = Instant::now();
            let medida = pastas::medir(&caminho, |parcial| {
                if ultimo.elapsed() < INTERVALO {
                    return true;
                }
                ultimo = Instant::now();
                guardar(parcial, false)
            });
            if let Some(medida) = medida {
                guardar(medida, true);
            }
        }
    });
}

fn comecar(fraca: &Fraca, comum: &EstadoComum, parar: &Arc<AtomicBool>) {
    let mut estado = comum.lock().unwrap();
    let Some(disco) = estado.disco_de_destino() else { return };
    if estado.backup.is_some() {
        return;
    }
    let (fat32, nome) = (disco.fat32, estado.nome.clone());
    let raiz = match pastas::pasta_de_teste() {
        Some(teste) => teste.join("destino"),
        None => PathBuf::from(format!("{}:\\", disco.letra)),
    };
    if estado.quer_so_a_lista() {
        if matches!(estado.so_a_lista, SoALista::Nao) {
            estado.so_a_lista = SoALista::Salvando;
            mostrar(&fraca.unwrap(), &estado);
            drop(estado);
            let (fraca, comum) = (fraca.clone(), comum.clone());
            thread::spawn(move || {
                let pronta = copia::salvar_so_a_lista(&raiz, &nome);
                comum.lock().unwrap().so_a_lista = SoALista::Pronta(pronta);
                redesenhar(&fraca, &comum);
            });
        }
        return;
    }
    let lista = !estado.sem_lista;
    let a_copiar = estado.a_copiar();
    let origens: Vec<Origem> =
        a_copiar.iter().map(|(_, p)| Origem { nome: p.nome.clone(), caminho: p.caminho.clone() }).collect();
    estado.backup = Some(Backup {
        pastas: a_copiar.iter().map(|(i, p)| (*i, p.medida.bytes)).collect(),
        nome_do_disco: format!("{} ({}:)", disco.nome, disco.letra),
        etapa: Etapa::Copiando,
        atual: 0,
        bytes_da_pasta: 0,
        arquivo: PathBuf::new(),
        bytes_do_arquivo: (0, 0),
        prontos: 0,
        recentes: VecDeque::new(),
        falharam: 0,
        falhas: VecDeque::new(),
        amostras: VecDeque::new(),
        resultado: None,
    });
    parar.store(false, Relaxed);
    let janela = fraca.unwrap();
    janela.set_confirmando(false);
    mostrar(&janela, &estado);
    drop(estado);

    let (fraca, comum, parar) = (fraca.clone(), comum.clone(), parar.clone());
    thread::spawn(move || {
        let mut ultimo = Instant::now() - INTERVALO;
        let pedido = Pedido { origens: &origens, raiz: &raiz, nome: &nome, lista, fat32 };
        let resultado = copia::fazer_backup(&pedido, &parar, |aviso| {
            let andamento = match aviso {
                Aviso::Andamento(andamento) => andamento,
                Aviso::Arquivo { etapa, caminho, bytes, falha } => {
                    if let Some(backup) = &mut comum.lock().unwrap().backup {
                        backup.terminou_arquivo(etapa, caminho, bytes, falha);
                    }
                    return; // aparece na tela junto com o próximo andamento
                }
            };
            if cfg!(feature = "teste") {
                thread::sleep(Duration::from_millis(60));
            }
            if ultimo.elapsed() < INTERVALO {
                return;
            }
            ultimo = Instant::now();
            if let Some(backup) = &mut comum.lock().unwrap().backup {
                backup.anotar(andamento);
            }
            redesenhar(&fraca, &comum);
        });
        if let Some(backup) = &mut comum.lock().unwrap().backup {
            backup.resultado = Some(resultado);
        }
        redesenhar(&fraca, &comum);
    });
}

impl Backup {
    fn mudar_etapa(&mut self, etapa: Etapa) {
        if self.etapa != etapa {
            self.etapa = etapa;
            self.amostras.clear(); // ler e gravar têm velocidades diferentes
            self.recentes.clear();
            self.prontos = 0;
        }
    }

    fn terminou_arquivo(&mut self, etapa: Etapa, caminho: &Path, bytes: u64, falha: Option<&str>) {
        self.mudar_etapa(etapa);
        self.arquivo = PathBuf::new(); // não é mais o da vez
        if let Some(motivo) = falha {
            self.falharam += 1;
            self.falhas.push_front((caminho.into(), motivo.into()));
            self.falhas.truncate(FALHAS_NO_ANDAMENTO);
        } else {
            self.prontos += 1;
            self.recentes.push_front((caminho.into(), bytes));
            self.recentes.truncate(MAXIMO_DE_RECENTES);
        }
    }

    fn anotar(&mut self, andamento: Andamento) {
        self.mudar_etapa(andamento.etapa);
        self.atual = andamento.pasta;
        self.bytes_da_pasta = andamento.bytes_da_pasta;
        self.arquivo = andamento.arquivo.into();
        self.bytes_do_arquivo = andamento.bytes_do_arquivo;
        self.amostras.push_back((Instant::now(), self.feitos()));
        while self.amostras.front().is_some_and(|(quando, _)| quando.elapsed() > Duration::from_secs(20)) {
            self.amostras.pop_front();
        }
    }

    fn total(&self) -> u64 {
        self.pastas.iter().map(|(_, bytes)| bytes).sum()
    }

    fn feitos(&self) -> u64 {
        let anteriores: u64 = self.pastas[..self.atual].iter().map(|(_, bytes)| bytes).sum();
        anteriores + self.bytes_da_pasta.min(self.pastas[self.atual].1)
    }

    /// Bytes por segundo nos últimos 20 segundos. None enquanto é cedo para saber.
    fn velocidade(&self) -> Option<f64> {
        let ((t0, b0), (t1, b1)) = (self.amostras.front()?, self.amostras.back()?);
        let segundos = t1.duration_since(*t0).as_secs_f64();
        (segundos > 2.0 && b1 > b0).then(|| (b1 - b0) as f64 / segundos)
    }
}

// ---------------------------------------------------------------------------
// Do Estado para a tela
// ---------------------------------------------------------------------------
fn mostrar(janela: &Janela, estado: &Estado) {
    let fase = match &estado.backup {
        None if matches!(estado.so_a_lista, SoALista::Pronta(_)) => Fase::Fim,
        None => Fase::Escolha,
        Some(Backup { resultado: Some(_), .. }) => Fase::Fim,
        Some(Backup { etapa: Etapa::Copiando, .. }) => Fase::Copiando,
        Some(Backup { etapa: Etapa::Conferindo, .. }) => Fase::Conferindo,
    };
    if fase != janela.get_fase() {
        janela.set_confirmando(false);
        janela.set_parando(false);
        janela.set_editando_nome(false);
        janela.set_fase(fase);
        match estado.backup.as_ref().map(|b| &b.resultado) {
            Some(Some(resultado)) => barra::terminou(janela.window(), barra::do_fim(resultado)),
            Some(None) => {} // a barra anda junto com a tela, logo abaixo
            None => barra::mostrar(janela.window(), barra::Sinal::Nada),
        }
    }
    match &estado.backup {
        None => match &estado.so_a_lista {
            SoALista::Pronta(lista) => mostrar_lista_salva(janela, estado, lista),
            _ => mostrar_escolha(janela, estado),
        },
        Some(backup) => match &backup.resultado {
            None => {
                barra::mostrar(janela.window(), barra::andamento(backup.etapa, backup.feitos(), backup.total()));
                mostrar_andamento(janela, estado, backup);
            }
            Some(resultado) => mostrar_resultado(janela, estado, resultado),
        },
    }
}

fn mostrar_escolha(janela: &Janela, estado: &Estado) {
    let linha = |(i, p): (usize, &Pasta)| {
        let junto = estado.vai_junto_com(i).map(|j| &estado.pastas[j].nome);
        LinhaPasta {
            id: p.id as i32,
            icone: p.icone,
            nome: p.nome.as_str().into(),
            adicionada: p.grupo == Grupo::Adicionada,
            detalhe: match (junto, p.medida.falhas) {
                (Some(nome), _) => format!("Vai junto com {nome}"),
                (None, 0) => p.caminho.display().to_string(),
                (None, n) => quantos(n as u64, "item não pôde ser lido", "itens não puderam ser lidos"),
            }
            .into(),
            alerta: junto.is_none() && p.medida.falhas > 0,
            tamanho: if p.pronta || p.medida.bytes > 0 { tamanho(p.medida.bytes) } else { "…".into() }.into(),
            pronta: p.pronta,
            marca: match (junto, p.marcada) {
                (Some(_), _) => Marca::Junto,
                (None, true) => Marca::Cheia,
                (None, false) => Marca::Vazia,
            },
        }
    };
    let todas = || estado.pastas.iter().enumerate();
    let (encontradas, principais): (Vec<_>, Vec<_>) = todas().partition(|(_, p)| p.grupo == Grupo::Encontrada);
    janela.set_grupo_aberto(estado.grupo_aberto);
    janela.set_tem_grupo(!encontradas.is_empty() || !estado.outras_contas.is_empty());
    let (detalhe, alerta) = detalhe_do_grupo(estado);
    janela.set_grupo_detalhe(detalhe.into());
    janela.set_grupo_alerta(alerta);
    let (encontradas, contas) = if estado.grupo_aberto { (encontradas, &estado.outras_contas[..]) } else { (vec![], &[][..]) };
    atualizar(&janela.get_outras_contas(), contas.iter().map(SharedString::from).collect());
    atualizar(&janela.get_encontradas(), encontradas.into_iter().map(linha).collect());
    atualizar(&janela.get_pastas(), principais.into_iter().map(linha).collect());

    janela.set_tem_adicionadas(estado.pastas.iter().any(|p| p.grupo == Grupo::Adicionada));
    janela.set_recado(estado.recado.as_deref().unwrap_or_default().into());
    janela.set_todas(if !estado.pastas.iter().any(|p| p.marcada) {
        Marca::Vazia
    } else if estado.tudo_marcado() {
        Marca::Cheia
    } else {
        Marca::Parcial
    });

    atualizar(&janela.get_discos(), linhas_dos_discos(estado));
    janela.set_procurando_discos(estado.discos.is_none());
    janela.set_sem_sugestao(estado.discos.as_ref().is_some_and(|d| discos::sugerir(d).is_none()));
    janela.set_nome_do_backup(copia::limpar_nome(&estado.nome).into());
    janela.set_data_do_backup(copia::agora().0.into());
    let so_a_lista = estado.quer_so_a_lista();
    janela.set_so_a_lista(so_a_lista);
    janela.set_nome_da_pasta(if so_a_lista {
        copia::nome_do_arquivo(&estado.nome).into()
    } else {
        copia::nome_da_pasta(&estado.nome).into()
    });

    janela.set_com_lista(!estado.sem_lista);
    janela.set_botao_comecar(if so_a_lista { "Salvar lista" } else { "Fazer backup" }.into());

    let aviso = aviso_da_escolha(estado);
    janela.set_resumo(aviso.resumo.into());
    janela.set_aviso(aviso.texto.into());
    janela.set_aviso_alerta(aviso.alerta);
    janela.set_pode_comecar(aviso.pode_comecar);
}

fn linhas_dos_discos(estado: &Estado) -> Vec<LinhaDisco> {
    let discos = estado.discos.as_deref().unwrap_or_default();
    let sugerido = discos::sugerir(discos);
    let total: u64 = estado.a_copiar().iter().map(|(_, p)| p.medida.bytes).sum();
    let linha = |d: &Disco| LinhaDisco {
        nome: format!("{} ({}:)", d.nome, d.letra).into(),
        detalhe: match d.risco {
            Risco::Nenhum => format!("{} livres de {}", tamanho(d.livre), tamanho(d.total)),
            Risco::Desconhecido => format!("{} livres. Pode estar no disco do Windows", tamanho(d.livre)),
            Risco::MesmoDisco => format!("{} livres. É o mesmo disco do Windows", tamanho(d.livre)),
            Risco::DiscoDoWindows => "Disco do Windows: o backup some se você formatar".into(),
        }
        .into(),
        alerta: d.risco != Risco::Nenhum,
        escolhido: estado.destino == Some(d.letra),
        sugerido: sugerido == Some(d.letra) && total <= d.livre,
    };
    discos.iter().map(linha).collect()
}

/// A frase da linha "Outras pastas", e se ela é um alerta
fn detalhe_do_grupo(estado: &Estado) -> (String, bool) {
    let encontradas: Vec<&Pasta> = estado.pastas.iter().filter(|p| p.grupo == Grupo::Encontrada).collect();
    let marcadas = encontradas.iter().filter(|p| p.marcada).count();
    let nomes: Vec<&str> = encontradas.iter().map(|p| p.nome.as_str()).collect();
    let contas = estado.outras_contas.join(", ");
    match (estado.grupo_aberto, marcadas) {
        (true, _) if nomes.is_empty() => ("Nenhuma pasta para marcar aqui".into(), false),
        (true, _) => ("Marque as que quiser salvar".into(), false),
        (false, 0) => match estado.outras_contas.len() {
            0 => (format!("Clique para ver: {}", nomes.join(", ")), false),
            1 => (format!("Este PC tem outro usuário: {contas}"), true),
            _ => (format!("Este PC tem outros usuários: {contas}"), true),
        },
        (false, n) => (format!("{} de {}", quantos(n as u64, "marcada", "marcadas"), nomes.len()), false),
    }
}

/// O que aparece ao lado do botão de começar, e se ele pode ser clicado
#[derive(Debug)]
struct AvisoDaEscolha {
    /// O que será salvo
    resumo: String,
    texto: String,
    alerta: bool,
    pode_comecar: bool,
}

/// O aviso ao lado do botão. None, se o disco for seguro.
fn risco_em_poucas_palavras(risco: Risco) -> Option<&'static str> {
    match risco {
        Risco::Nenhum => None,
        Risco::Desconhecido => Some("Pode estar no disco do Windows. Prefira outro"),
        Risco::MesmoDisco => Some("Mesmo disco do Windows: pode sumir se você formatar"),
        Risco::DiscoDoWindows => Some("Disco do Windows: o backup some se você formatar"),
    }
}

fn aviso_da_escolha(estado: &Estado) -> AvisoDaEscolha {
    let marcadas: Vec<&Pasta> = estado.a_copiar().into_iter().map(|(_, p)| p).collect();
    let total: u64 = marcadas.iter().map(|p| p.medida.bytes).sum();
    let maior = marcadas.iter().map(|p| p.medida.maior).max().unwrap_or(0);
    let contando = marcadas.iter().any(|p| !p.pronta);
    let so_a_lista = estado.quer_so_a_lista();

    let mut alerta = false;
    let mut pode_comecar = false;
    let texto = match estado.disco_de_destino() {
        _ if marcadas.is_empty() && !so_a_lista => "Marque pelo menos uma para continuar".to_string(),
        None if estado.discos.is_none() => "Procurando discos…".into(),
        None => "Conecte um HD externo ou pendrive".into(),
        // O Windows só deixa criar pastas direto em C:\, e a lista é um arquivo solto
        Some(d) if so_a_lista && d.risco == Risco::DiscoDoWindows => {
            alerta = true;
            "O Windows não deixa salvar a lista aqui".into()
        }
        // Em destaque, para ninguém achar que está fazendo um backup dos arquivos
        Some(d) if so_a_lista => {
            alerta = true;
            pode_comecar = matches!(estado.so_a_lista, SoALista::Nao);
            risco_em_poucas_palavras(d.risco).unwrap_or("Nenhuma pasta será copiada").into()
        }
        Some(d) if total > d.livre => {
            alerta = true;
            format!("Não cabe em {}: faltam {}", d.letra, tamanho(total - d.livre))
        }
        Some(_) if contando => "Calculando o tamanho…".into(),
        Some(d) => {
            pode_comecar = true;
            alerta = true;
            match risco_em_poucas_palavras(d.risco) {
                Some(aviso) => aviso.into(),
                None if d.fat32 && maior > copia::LIMITE_FAT32 => {
                    format!("{}: usa FAT32, e arquivos de mais de 4 GB ficarão de fora", d.letra)
                }
                None => {
                    alerta = false;
                    format!("Cabe em {}:, com {} de sobra", d.letra, tamanho(d.livre - total))
                }
            }
        }
    };
    let resumo = if so_a_lista {
        "Só a lista de programas".into()
    } else if marcadas.is_empty() {
        "Nenhuma pasta marcada".into()
    } else {
        format!("{}, {}", quantos(marcadas.len() as u64, "pasta", "pastas"), tamanho(total))
    };
    AvisoDaEscolha { resumo, texto, alerta, pode_comecar }
}

fn linha_de_arquivo(caminho: &Path, detalhe: String, situacao: SituacaoDoArquivo) -> LinhaArquivo {
    LinhaArquivo {
        nome: nome_de(caminho).into(),
        pasta: caminho.parent().unwrap_or(Path::new("")).to_string_lossy().as_ref().into(),
        detalhe: detalhe.into(),
        situacao,
    }
}

fn mostrar_andamento(janela: &Janela, estado: &Estado, backup: &Backup) {
    let copiando = backup.etapa == Etapa::Copiando;
    let (total, feitos) = (backup.total(), backup.feitos());
    let nome = &estado.pastas[backup.pastas[backup.atual].0].nome;

    let mut detalhe = format!("{} de {}", tamanho(feitos), tamanho(total));
    let falta = match backup.velocidade() {
        Some(velocidade) => {
            detalhe += &format!(", a {}/s", tamanho(velocidade as u64));
            tempo_restante(total.saturating_sub(feitos) as f64 / velocidade)
        }
        None => "Calculando o tempo…".into(),
    };
    janela.set_titulo(format!("{} {nome}", if copiando { "Copiando" } else { "Conferindo" }).into());
    janela.set_fracao(if total == 0 { 0.0 } else { (feitos as f64 / total as f64) as f32 });
    janela.set_falta(falta.into());
    janela.set_detalhe(detalhe.into());

    // As falhas ficam em cima, para não passarem despercebidas; depois o arquivo da vez e os
    // que acabaram de ficar prontos
    let falhas = backup.falhas.iter().map(|(caminho, motivo)| {
        linha_de_arquivo(caminho, motivo.clone(), SituacaoDoArquivo::Falhou)
    });
    let (feito, tamanho_dele) = backup.bytes_do_arquivo;
    let da_vez = (!backup.arquivo.as_os_str().is_empty()).then(|| {
        let detalhe = if tamanho_dele >= 32 * 1024 * 1024 {
            format!("{}% de {}", feito.min(tamanho_dele) * 100 / tamanho_dele, tamanho(tamanho_dele))
        } else {
            tamanho(tamanho_dele)
        };
        linha_de_arquivo(&backup.arquivo, detalhe, SituacaoDoArquivo::Andando)
    });
    let prontos = backup.recentes.iter().map(|(caminho, bytes)| {
        linha_de_arquivo(caminho, tamanho(*bytes), SituacaoDoArquivo::Pronto)
    });
    atualizar(&janela.get_arquivos(), falhas.chain(da_vez).chain(prontos).collect());
    janela.set_arquivos_titulo(if copiando { "Arquivos copiados" } else { "Arquivos conferidos" }.into());
    janela.set_arquivos_prontos(quantos(backup.prontos, "pronto", "prontos").into());
    janela.set_arquivos_falhas(match backup.falharam {
        0 => Default::default(),
        n => quantos(n, "falha", "falhas").into(),
    });

    let linhas = backup.pastas.iter().enumerate().map(|(i, (pasta, bytes))| LinhaAndamento {
        icone: estado.pastas[*pasta].icone,
        nome: estado.pastas[*pasta].nome.as_str().into(),
        situacao: if i == backup.atual {
            let parte = backup.bytes_da_pasta.min(*bytes) as f64 / (*bytes).max(1) as f64;
            format!("{:.0}%", (parte * 100.0).floor())
        } else {
            match (i < backup.atual, copiando) {
                (true, true) => "Copiada",
                (true, false) => "Conferida",
                (false, true) => "Na fila",
                (false, false) => "Copiada",
            }
            .into()
        }
        .into(),
        feita: i < backup.atual,
        atual: i == backup.atual,
    });
    atualizar(&janela.get_andamento(), linhas.collect());

    janela.set_resumo(format!("Salvando em {}", backup.nome_do_disco).into());
    janela.set_aviso(if copiando {
        "Etapa 1 de 2. Você pode continuar usando o PC".into()
    } else {
        "Etapa 2 de 2. Comparando a cópia com o original".into()
    });
    janela.set_aviso_alerta(false);
}

/// O que a tela final diz
struct TelaDoFim {
    titulo: String,
    resumo: String,
    /// O que a pessoa precisa saber antes de formatar o PC, do mais grave para o menos
    avisos: Vec<LinhaRecado>,
    bom_saber: Vec<LinhaRecado>,
}

fn recado(icone: IconeDeRecado, titulo: impl Into<SharedString>, detalhe: impl Into<SharedString>) -> LinhaRecado {
    LinhaRecado { icone, titulo: titulo.into(), detalhe: detalhe.into() }
}

fn tirar_com_seguranca() -> LinhaRecado {
    recado(IconeDeRecado::Tirar, "Antes de desconectar o disco", "Use “Remover hardware com segurança”")
}

fn tela_do_fim(estado: &Estado, r: &Resultado) -> TelaDoFim {
    let falhas = r.falhas.len() as u64;
    let titulo = match &r.fim {
        Fim::Conferido if falhas == 0 => "Backup concluído".into(),
        Fim::Conferido => format!("Backup concluído, com {}", quantos(falhas, "falha", "falhas")),
        Fim::SemConferir => "Backup concluído, sem conferir".into(),
        Fim::Cancelado => "Backup cancelado".into(),
        Fim::Desconectado(_) => "O disco de destino foi desconectado".into(),
        Fim::Interrompido(motivo) => motivo.clone(),
    };
    let feito = match (r.fim == Fim::Conferido && falhas == 0, r.arquivos) {
        (true, 1) => "copiado e conferido",
        (true, _) => "copiados e conferidos",
        (false, 1) => "copiado",
        (false, _) => "copiados",
    };
    let resumo = format!("{} ({}) {feito}", quantos(r.arquivos, "arquivo", "arquivos"), tamanho(r.bytes));

    let mut avisos: Vec<LinhaRecado> = Vec::new();
    if r.terminou() {
        avisos.extend(aviso_de_risco(estado.risco(), false));
    }
    let (titulo_do_aviso, detalhe) = match &r.fim {
        Fim::Conferido => ("", ""),
        Fim::SemConferir => ("A conferência foi pulada", "Abra alguns arquivos do backup antes de formatar o PC."),
        Fim::Desconectado(Etapa::Copiando) => ("O backup ficou incompleto", "Conecte o disco e faça o backup de novo."),
        Fim::Desconectado(Etapa::Conferindo) => ("A conferência não terminou", "Conecte o disco e faça o backup de novo."),
        Fim::Cancelado | Fim::Interrompido(_) => {
            ("O backup ficou incompleto", "Faltam arquivos. Faça o backup de novo antes de formatar o PC.")
        }
    };
    if !titulo_do_aviso.is_empty() {
        avisos.push(recado(IconeDeRecado::Atencao, titulo_do_aviso, detalhe));
    }
    // Sem o disco, não há relatório para ver
    let com_relatorio = |detalhe: &str, n: usize| match &r.fim {
        Fim::Desconectado(_) => detalhe.to_string(),
        _ => format!("{detalhe}. Veja {} no relatório", if n == 1 { "qual" } else { "quais" }),
    };
    if !r.atalhos.is_empty() {
        let n = r.atalhos.len();
        let detalhe = if n == 1 {
            "O que há na pasta para onde ele leva pode estar fora do backup"
        } else {
            "O que há nas pastas para onde eles levam pode estar fora do backup"
        };
        let titulo = quantos(n as u64, "atalho não foi copiado", "atalhos não foram copiados");
        avisos.push(recado(IconeDeRecado::Atencao, titulo, com_relatorio(detalhe, n) + "."));
    }
    if falhas > 0 {
        let titulo = quantos(falhas, "item falhou", "itens falharam");
        let quais = if falhas == 1 { "qual é" } else { "quais são" };
        avisos.push(recado(IconeDeRecado::Atencao, titulo, format!("Veja {quais} antes de formatar o PC.")));
    }

    let mut bom_saber = Vec::new();
    if !r.na_nuvem.is_empty() {
        let n = r.na_nuvem.len();
        let detalhe =
            if n == 1 { "Continua na nuvem e não foi copiado" } else { "Continuam na nuvem e não foram copiados" };
        let titulo = quantos(n as u64, "arquivo está só no OneDrive", "arquivos estão só no OneDrive");
        bom_saber.push(recado(IconeDeRecado::Nuvem, titulo, com_relatorio(detalhe, n)));
    }
    if r.nome_preso() {
        bom_saber.push(recado(
            IconeDeRecado::Pasta,
            "A pasta ficou com “(incompleto)” no nome",
            "A cópia terminou, mas a pasta estava aberta em outro programa. Você pode tirar essa palavra",
        ));
    }
    if r.terminou() && r.lista == Lista::Falhou {
        bom_saber.push(recado(
            IconeDeRecado::Lista,
            "Não deu para fazer a lista de programas",
            "Isso não atrapalhou a cópia dos arquivos",
        ));
    }
    if r.terminou() && estado.disco_de_destino().is_some_and(|d| d.removivel) {
        bom_saber.push(tirar_com_seguranca());
    }
    if r.terminou() && r.lista == Lista::Gravada {
        bom_saber.push(recado(IconeDeRecado::Lista, "Lista de programas salva", "Está dentro da pasta do backup"));
    }
    TelaDoFim { titulo, resumo, avisos, bom_saber }
}

fn mostrar_resultado(janela: &Janela, estado: &Estado, r: &Resultado) {
    let falhas = r.falhas.len();
    let tela = tela_do_fim(estado, r);
    janela.set_sucesso(tela.avisos.is_empty());
    mostrar_fim(janela, tela);

    let linhas = r.falhas.iter().take(MAXIMO_DE_FALHAS).map(|f| LinhaFalha {
        nome: f.caminho.file_name().unwrap_or(f.caminho.as_os_str()).to_string_lossy().as_ref().into(),
        motivo: match f.caminho.parent() {
            Some(pasta) => format!("{}, em {}", f.motivo, pasta.display()),
            None => f.motivo.clone(),
        }
        .into(),
    });
    atualizar(&janela.get_falhas(), linhas.collect());
    // Sem o disco, não há relatório nem pasta para abrir
    let desconectado = matches!(r.fim, Fim::Desconectado(_));
    janela.set_mais_falhas(match falhas.saturating_sub(MAXIMO_DE_FALHAS) {
        0 => Default::default(),
        n if desconectado => format!("E mais {n}").into(),
        n => format!("E mais {n}, no relatório dentro da pasta").into(),
    });

    let nome = r.destino.as_ref().and_then(|d| d.file_name()).unwrap_or_default();
    janela.set_botao_abrir("Abrir pasta".into());
    janela.set_tem_pasta(r.destino.is_some() && !desconectado);
    janela.set_resumo(if r.destino.is_some() { "Pasta do backup" } else { "Nada foi salvo" }.into());
    janela.set_aviso(nome.to_string_lossy().as_ref().into());
    janela.set_aviso_alerta(false);
}

fn mostrar_fim(janela: &Janela, tela: TelaDoFim) {
    janela.set_titulo(tela.titulo.into());
    janela.set_detalhe(tela.resumo.into());
    atualizar(&janela.get_avisos(), tela.avisos);
    atualizar(&janela.get_bom_saber(), tela.bom_saber);
}

/// O que fazer se o backup, ou só a lista, está num disco que some ao formatar
fn aviso_de_risco(risco: Risco, lista: bool) -> Option<LinhaRecado> {
    let (ele, no_comeco, copie) =
        if lista { ("a lista", "A lista", "Copie-a") } else { ("o backup", "O backup", "Copie-o") };
    let (titulo, motivo) = match risco {
        Risco::Nenhum => return None,
        Risco::Desconhecido => ("Confira antes de formatar o PC", format!("{no_comeco} pode estar no disco do Windows.")),
        Risco::MesmoDisco => ("Ainda não formate o PC", format!("{no_comeco} está no mesmo disco do Windows.")),
        Risco::DiscoDoWindows => ("Ainda não formate o PC", format!("Formatar apagaria {ele}.")),
    };
    Some(recado(IconeDeRecado::Atencao, titulo, format!("{motivo} {copie} para outro disco.")))
}

/// A tela final de quem salvou só a lista de programas, sem copiar nenhuma pasta
fn mostrar_lista_salva(janela: &Janela, estado: &Estado, lista: &Result<(PathBuf, usize), String>) {
    let risco = estado.risco();
    let (tela, arquivo) = match lista {
        Ok((arquivo, n)) => {
            let nada = "Nenhum arquivo seu foi copiado";
            let mut bom_saber = vec![recado(IconeDeRecado::Lista, nada, "Só a lista de programas foi salva")];
            if estado.disco_de_destino().is_some_and(|d| d.removivel) {
                bom_saber.push(tirar_com_seguranca());
            }
            let tela = TelaDoFim {
                titulo: "Lista salva".into(),
                resumo: quantos(*n as u64, "programa", "programas"),
                avisos: aviso_de_risco(risco, true).into_iter().collect(),
                bom_saber,
            };
            (tela, nome_de(arquivo))
        }
        Err(motivo) => {
            let (titulo, resumo) = ("Não deu para salvar a lista".into(), format!("O motivo: {motivo}"));
            (TelaDoFim { titulo, resumo, avisos: vec![], bom_saber: vec![] }, String::new())
        }
    };
    mostrar_fim(janela, tela);
    janela.set_sucesso(lista.is_ok() && risco == Risco::Nenhum);
    atualizar(&janela.get_falhas(), vec![]);
    janela.set_mais_falhas(Default::default());
    janela.set_botao_abrir("Abrir lista".into());
    janela.set_tem_pasta(lista.is_ok());
    janela.set_resumo(if lista.is_ok() { "Lista de programas" } else { "Nada foi salvo" }.into());
    janela.set_aviso(arquivo.into());
    janela.set_aviso_alerta(false);
}

/// Troca só as linhas que mudaram, para não perder o foco do teclado nem piscar.
fn atualizar<T: Clone + PartialEq + 'static>(modelo: &ModelRc<T>, linhas: Vec<T>) {
    let modelo = modelo.as_any().downcast_ref::<VecModel<T>>().unwrap();
    if modelo.row_count() != linhas.len() {
        modelo.set_vec(linhas);
        return;
    }
    for (i, linha) in linhas.into_iter().enumerate() {
        if modelo.row_data(i).as_ref() != Some(&linha) {
            modelo.set_row_data(i, linha);
        }
    }
}

// ---------------------------------------------------------------------------
// Textos
// ---------------------------------------------------------------------------
/// 1536 -> "1,5 KB" (com vírgula, e contando de 1024 em 1024 como o Explorer)
fn tamanho(bytes: u64) -> String {
    let mut valor = bytes as f64;
    let mut unidade = "bytes";
    for proxima in ["KB", "MB", "GB", "TB"] {
        if valor < 1024.0 {
            break;
        }
        valor /= 1024.0;
        unidade = proxima;
    }
    let casas = if unidade == "bytes" || valor >= 100.0 { 0 } else { 1 };
    format!("{valor:.casas$} {unidade}").replace('.', ",")
}

/// (29168, "arquivo", "arquivos") -> "29.168 arquivos"
fn quantos(n: u64, um: &str, varios: &str) -> String {
    let digitos = n.to_string();
    let mut numero = String::new();
    for (i, digito) in digitos.chars().enumerate() {
        if i > 0 && (digitos.len() - i) % 3 == 0 {
            numero.push('.');
        }
        numero.push(digito);
    }
    format!("{numero} {}", if n == 1 { um } else { varios })
}

fn tempo_restante(segundos: f64) -> String {
    let minutos = (segundos / 60.0).ceil() as u64;
    match minutos {
        0 | 1 => "Falta menos de 1 min".into(),
        2..60 => format!("Faltam cerca de {minutos} min"),
        _ => format!("Faltam cerca de {} h {:02} min", minutos / 60, minutos % 60),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_a_lista_e_salva_quando_nenhuma_pasta_esta_marcada() {
        let mut estado = Estado::default();
        estado.acrescentar("Documentos".into(), r"Q:\Documentos".into(), 1, Grupo::Padrao, true);
        assert!(!estado.quer_so_a_lista());
        estado.alternar_todas(); // desmarca as pastas, mas não a lista
        assert!(estado.quer_so_a_lista());
        estado.sem_lista = true;
        assert!(!estado.quer_so_a_lista());
    }

    #[test]
    fn o_grupo_fechado_avisa_que_o_pc_tem_outras_contas() {
        let mut estado = Estado::default();
        let detalhe = |estado: &Estado| {
            let (texto, alerta) = detalhe_do_grupo(estado);
            format!("{}{texto}", if alerta { "! " } else { "" })
        };
        estado.acrescentar("Projetos".into(), r"Q:\Projetos".into(), 6, Grupo::Encontrada, false);
        assert_eq!(detalhe(&estado), "Clique para ver: Projetos");
        estado.outras_contas = vec!["Maria".into()];
        assert_eq!(detalhe(&estado), "! Este PC tem outro usuário: Maria");
        estado.outras_contas.push("João".into());
        assert_eq!(detalhe(&estado), "! Este PC tem outros usuários: Maria, João");
        // Quem marcou uma já abriu o grupo e viu o aviso de cada conta
        estado.pastas[0].marcada = true;
        assert_eq!(detalhe(&estado), "1 marcada de 1");
        estado.grupo_aberto = true;
        assert_eq!(detalhe(&estado), "Marque as que quiser salvar");
        // Só outras contas, sem nenhuma pasta para marcar
        estado.pastas.clear();
        assert_eq!(detalhe(&estado), "Nenhuma pasta para marcar aqui");
    }

    #[test]
    fn as_seis_do_windows_nao_se_repetem_no_grupo() {
        let mut estado = Estado::default();
        estado.acrescentar("Documentos".into(), r"Q:\Ana\Documents".into(), 1, Grupo::Padrao, true);
        estado.por_encontradas(vec![r"Q:\Ana\documents".into(), r"Q:\Ana\Projetos".into()]);
        let lista: Vec<_> = estado.pastas.iter().map(|p| (p.nome.as_str(), p.marcada)).collect();
        assert_eq!(lista, [("Documentos", true), ("Projetos", false)]);
    }

    /// Uma pasta de 100 bytes marcada, já medida, e um disco de destino escolhido
    fn escolha(risco: Risco) -> Estado {
        let mut estado = Estado::default();
        estado.acrescentar("Documentos".into(), r"Q:\Documentos".into(), 1, Grupo::Padrao, true);
        estado.pastas[0].medida.bytes = 100;
        estado.pastas[0].pronta = true;
        estado.discos = Some(vec![Disco {
            letra: 'D', nome: "Dados".into(), livre: 1000, total: 2000, removivel: false, fat32: false, risco,
        }]);
        estado.destino = Some('D');
        estado
    }

    #[test]
    fn avisa_ao_lado_do_botao_se_o_backup_some_ao_formatar() {
        let aviso = |risco| aviso_da_escolha(&escolha(risco));
        let normal = aviso(Risco::Nenhum);
        assert_eq!((normal.texto.as_str(), normal.alerta, normal.pode_comecar), ("Cabe em D:, com 900 bytes de sobra", false, true));
        // Dá para continuar, porque pode ser de propósito, mas em destaque
        for (risco, texto) in [
            (Risco::DiscoDoWindows, "Disco do Windows: o backup some se você formatar"),
            (Risco::MesmoDisco, "Mesmo disco do Windows: pode sumir se você formatar"),
            (Risco::Desconhecido, "Pode estar no disco do Windows. Prefira outro"),
        ] {
            let aviso = aviso(risco);
            assert_eq!((aviso.texto.as_str(), aviso.alerta, aviso.pode_comecar), (texto, true, true));
        }
    }

    #[test]
    fn o_aviso_de_risco_nao_esconde_que_o_backup_nao_cabe() {
        let mut estado = escolha(Risco::DiscoDoWindows);
        estado.pastas[0].medida.bytes = 1500;
        let aviso = aviso_da_escolha(&estado);
        assert!(aviso.texto.starts_with("Não cabe em D:") && !aviso.pode_comecar, "{aviso:?}");
    }

    #[test]
    fn so_a_lista_nao_vai_para_o_disco_do_windows() {
        let aviso = |risco| {
            let mut estado = escolha(risco);
            estado.pastas[0].marcada = false;
            let aviso = aviso_da_escolha(&estado);
            assert!(aviso.alerta);
            (aviso.texto, aviso.pode_comecar)
        };
        // O Windows só deixa criar pastas direto em C:\, e a lista é um arquivo solto
        assert_eq!(aviso(Risco::DiscoDoWindows), ("O Windows não deixa salvar a lista aqui".into(), false));
        assert_eq!(aviso(Risco::MesmoDisco), ("Mesmo disco do Windows: pode sumir se você formatar".into(), true));
        assert_eq!(aviso(Risco::Desconhecido), ("Pode estar no disco do Windows. Prefira outro".into(), true));
        assert_eq!(aviso(Risco::Nenhum), ("Nenhuma pasta será copiada".into(), true));
    }

    #[test]
    fn sem_disco_seguro_pede_um_e_nao_deixa_comecar() {
        let mut estado = escolha(Risco::DiscoDoWindows);
        estado.destino = discos::sugerir(estado.discos.as_ref().unwrap());
        let aviso = aviso_da_escolha(&estado);
        assert_eq!((aviso.texto.as_str(), aviso.pode_comecar), ("Conecte um HD externo ou pendrive", false));
    }

    #[test]
    fn a_etiqueta_fica_no_disco_sugerido_e_a_ordem_nao_muda() {
        let mut estado = escolha(Risco::Nenhum);
        let disco = |letra, removivel, livre, risco| Disco {
            letra, nome: "Disco".into(), livre, total: 1000, removivel, fat32: false, risco,
        };
        estado.discos = Some(vec![
            disco('C', false, 900, Risco::DiscoDoWindows),
            disco('D', false, 500, Risco::Nenhum),
            disco('E', true, 200, Risco::Nenhum),
        ]);
        // O usuário trocou a sugestão pelo D:, mas a etiqueta continua no pendrive
        estado.destino = Some('D');
        let linhas: Vec<_> =
            linhas_dos_discos(&estado).into_iter().map(|l| (l.nome.to_string(), l.sugerido, l.escolhido)).collect();
        assert_eq!(linhas, [
            ("Disco (C:)".into(), false, false),
            ("Disco (D:)".into(), false, true),
            ("Disco (E:)".into(), true, false),
        ]);
    }

    /// Um backup terminado sem nada fora do normal, num disco que sai do PC
    fn resultado(fim: Fim) -> Resultado {
        Resultado {
            destino: Some("Backup PC".into()), arquivos: 2, bytes: 10, na_nuvem: vec![], atalhos: vec![],
            lista: Lista::NaoPedida, falhas: vec![], fim,
        }
    }

    fn tela(r: &Resultado) -> TelaDoFim {
        tela_no_disco(Risco::Nenhum, r)
    }

    fn tela_no_disco(risco: Risco, r: &Resultado) -> TelaDoFim {
        let mut estado = escolha(risco);
        estado.discos.as_mut().unwrap()[0].removivel = true;
        tela_do_fim(&estado, r)
    }

    fn titulos(recados: &[LinhaRecado]) -> Vec<&str> {
        recados.iter().map(|r| r.titulo.as_str()).collect()
    }

    fn falha() -> copia::Falha {
        copia::Falha { caminho: r"Q:\nota.txt".into(), motivo: "está aberto em outro programa".into() }
    }

    const TIRAR: &str = "Antes de desconectar o disco";

    #[test]
    fn todo_risco_manda_nao_formatar_ou_conferir_antes() {
        for (risco, titulo) in [
            (Risco::DiscoDoWindows, "Ainda não formate o PC"),
            (Risco::MesmoDisco, "Ainda não formate o PC"),
            (Risco::Desconhecido, "Confira antes de formatar o PC"),
        ] {
            for fim in [Fim::Conferido, Fim::SemConferir] {
                let mut r = resultado(fim);
                r.falhas.push(falha());
                let tela = tela_no_disco(risco, &r);
                assert_eq!(tela.avisos[0].titulo, titulo, "o risco vem sempre primeiro");
                assert!(tela.avisos[0].detalhe.contains("Copie-o para outro disco"), "{risco:?}");
            }
            let lista = aviso_de_risco(risco, true).unwrap();
            assert_eq!(lista.titulo, titulo);
            assert!(lista.detalhe.contains("a lista") || lista.detalhe.contains("A lista"));
            assert!(lista.detalhe.contains("Copie-a para outro disco"));
        }
        assert!(aviso_de_risco(Risco::Nenhum, false).is_none());
    }

    #[test]
    fn so_o_backup_perfeito_fica_sem_caixa_amarela() {
        assert!(tela(&resultado(Fim::Conferido)).avisos.is_empty());
        const DE_NOVO: &str = "Conecte o disco e faça o backup de novo.";
        const FALTAM: &str = "Faltam arquivos. Faça o backup de novo antes de formatar o PC.";
        for (fim, titulo, detalhe) in [
            (Fim::SemConferir, "A conferência foi pulada", "Abra alguns arquivos do backup antes de formatar o PC."),
            (Fim::Cancelado, "O backup ficou incompleto", FALTAM),
            (Fim::Desconectado(Etapa::Copiando), "O backup ficou incompleto", DE_NOVO),
            (Fim::Desconectado(Etapa::Conferindo), "A conferência não terminou", DE_NOVO),
            (Fim::Interrompido("o disco encheu".into()), "O backup ficou incompleto", FALTAM),
        ] {
            let avisos = tela(&resultado(fim)).avisos;
            assert_eq!((avisos.len(), avisos[0].titulo.as_str(), avisos[0].detalhe.as_str()), (1, titulo, detalhe));
        }
    }

    #[test]
    fn toda_falha_aparece_nos_avisos_seja_qual_for_o_fim() {
        for fim in [
            Fim::Conferido, Fim::SemConferir, Fim::Cancelado, Fim::Desconectado(Etapa::Copiando),
            Fim::Desconectado(Etapa::Conferindo), Fim::Interrompido("o disco encheu".into()),
        ] {
            let mut r = resultado(fim);
            r.falhas.push(falha());
            let avisos = tela(&r).avisos;
            assert_eq!(titulos(&avisos).last(), Some(&"1 item falhou"));
            assert_eq!(avisos.last().unwrap().detalhe, "Veja qual é antes de formatar o PC.");
            r.falhas.push(falha());
            let avisos = tela(&r).avisos;
            assert_eq!(titulos(&avisos).last(), Some(&"2 itens falharam"));
            assert_eq!(avisos.last().unwrap().detalhe, "Veja quais são antes de formatar o PC.");
        }
    }

    #[test]
    fn o_resumo_so_diz_conferido_quando_tudo_foi_conferido() {
        let mut r = resultado(Fim::Conferido);
        assert_eq!(tela(&r).resumo, "2 arquivos (10 bytes) copiados e conferidos");
        r.arquivos = 1;
        assert_eq!(tela(&r).resumo, "1 arquivo (10 bytes) copiado e conferido");
        r.falhas.push(falha());
        assert_eq!(tela(&r).resumo, "1 arquivo (10 bytes) copiado");
        assert_eq!(tela(&r).titulo, "Backup concluído, com 1 falha");
        assert_eq!(tela(&resultado(Fim::SemConferir)).resumo, "2 arquivos (10 bytes) copiados");
    }

    #[test]
    fn lembra_de_remover_com_seguranca_mesmo_sem_conferir() {
        for fim in [Fim::Conferido, Fim::SemConferir] {
            assert!(titulos(&tela(&resultado(fim)).bom_saber).contains(&TIRAR));
        }
        for fim in [Fim::Desconectado(Etapa::Copiando), Fim::Cancelado] {
            assert!(!titulos(&tela(&resultado(fim)).bom_saber).contains(&TIRAR));
        }
    }

    #[test]
    fn explica_quando_o_nome_da_pasta_ficou_preso() {
        const EXPLICA: &str = "A pasta ficou com “(incompleto)” no nome";
        let explica = |pasta: &str, fim| {
            let r = Resultado { destino: Some(pasta.into()), ..resultado(fim) };
            let recado = tela(&r).bom_saber.into_iter().find(|r| r.titulo == EXPLICA);
            recado.is_some_and(|r| r.detalhe.starts_with("A cópia terminou, mas"))
        };
        assert!(explica("Backup PC (incompleto)", Fim::Conferido));
        assert!(!explica("Backup PC", Fim::Conferido));
        assert!(!explica("Backup PC (incompleto)", Fim::Cancelado));
    }

    #[test]
    fn a_etiqueta_some_se_o_backup_nao_cabe_no_disco() {
        let mut estado = escolha(Risco::Nenhum);
        assert!(linhas_dos_discos(&estado)[0].sugerido);
        estado.discos.as_mut().unwrap()[0].livre = 1;
        assert!(!linhas_dos_discos(&estado)[0].sugerido);
    }

    #[test]
    fn atalho_nao_copiado_vira_aviso() {
        let mut r = resultado(Fim::Conferido);
        r.atalhos = vec!["Jogos".into()];
        let avisos = tela(&r).avisos;
        assert_eq!(titulos(&avisos), ["1 atalho não foi copiado"]);
        assert_eq!(avisos[0].detalhe, "O que há na pasta para onde ele leva pode estar fora do backup. Veja qual no relatório.");
        r.atalhos.push("Fotos".into());
        r.falhas.push(falha());
        let avisos = tela(&r).avisos;
        // As falhas ficam por último, junto da lista do que falhou
        assert_eq!(titulos(&avisos), ["2 atalhos não foram copiados", "1 item falhou"]);
        assert_eq!(avisos[0].detalhe, "O que há nas pastas para onde eles levam pode estar fora do backup. Veja quais no relatório.");
        // Sem o disco, não há relatório para ver
        r.fim = Fim::Desconectado(Etapa::Copiando);
        assert!(tela(&r).avisos.iter().all(|a| !a.detalhe.contains("relatório")));
    }

    #[test]
    fn a_tela_final_diz_o_que_esta_so_no_onedrive() {
        let mut r = resultado(Fim::Conferido);
        assert_eq!(titulos(&tela(&r).bom_saber), [TIRAR]);
        r.na_nuvem = vec!["a.txt".into()];
        assert_eq!(titulos(&tela(&r).bom_saber), ["1 arquivo está só no OneDrive", TIRAR]);
        assert!(tela(&r).bom_saber[0].detalhe.contains("Veja qual no relatório"));
        r.na_nuvem = vec!["a.txt".into(); 3];
        assert_eq!(titulos(&tela(&r).bom_saber), ["3 arquivos estão só no OneDrive", TIRAR]);
        assert!(tela(&r).bom_saber[0].detalhe.contains("Veja quais no relatório"));
        assert!(tela(&r).avisos.is_empty(), "formatar não apaga a nuvem");
        r.fim = Fim::Desconectado(Etapa::Copiando);
        assert!(!tela(&r).bom_saber[0].detalhe.contains("relatório"));
    }

    #[test]
    fn a_tela_final_conta_o_que_houve_com_a_lista_de_programas() {
        let mut r = resultado(Fim::Conferido);
        r.lista = Lista::Gravada;
        assert_eq!(titulos(&tela(&r).bom_saber), [TIRAR, "Lista de programas salva"]);
        r.lista = Lista::Falhou;
        assert_eq!(titulos(&tela(&r).bom_saber), ["Não deu para fazer a lista de programas", TIRAR]);
    }

    #[test]
    fn a_linha_do_arquivo_separa_o_nome_da_pasta() {
        let caminho = Path::new(r"Q:\Ana\Downloads\nota.pdf");
        let linha = linha_de_arquivo(caminho, "8,4 MB".into(), SituacaoDoArquivo::Pronto);
        assert_eq!((linha.nome.as_str(), linha.pasta.as_str()), ("nota.pdf", r"Q:\Ana\Downloads"));
    }
}
