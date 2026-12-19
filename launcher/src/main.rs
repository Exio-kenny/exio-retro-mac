//! Launcher EXio Retro pour macOS.
//!
//! 1. Met a jour le client (dossier `retroclient` du manifeste public, le meme que sous Windows).
//! 2. Sert ce dossier en http sur 127.0.0.1 : le loader refuse de tourner en `file://`.
//! 3. Lance Ruffle (corrige pour les bibliotheques partagees de Dofus) sur `preloader.swf`.
//!
//! Le meme code tourne sous Windows, ce qui permet de l'essayer sans Mac.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod maj;
mod serveur;

use eframe::egui;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const URL_CLIENT: &str = "https://exio-retro.fr/client/";

/// Reglages, modifiables en ligne de commande pour les essais.
#[derive(Clone)]
pub struct Config {
    /// Adresse des fichiers du client (manifest.json et files/).
    pub url: String,
    /// Dossier des donnees du joueur (client telecharge, sauvegardes de Ruffle).
    pub donnees: PathBuf,
    /// Programme Ruffle a lancer.
    pub ruffle: PathBuf,
    /// Ne pas verifier les fichiers (essais).
    pub sans_maj: bool,
}

impl Config {
    fn lire() -> Result<Config, String> {
        let mut url = URL_CLIENT.to_string();
        let mut donnees = dirs::data_dir()
            .ok_or("dossier des donnees introuvable")?
            .join("EXio Retro");
        let mut ruffle = None;
        let mut sans_maj = false;
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--url" => url = args.next().ok_or("--url sans valeur")?,
                "--donnees" => donnees = PathBuf::from(args.next().ok_or("--donnees sans valeur")?),
                "--ruffle" => ruffle = Some(PathBuf::from(args.next().ok_or("--ruffle sans valeur")?)),
                "--sans-maj" => sans_maj = true,
                // macOS ajoute parfois -psn_... au lancement depuis le Finder
                x if x.starts_with("-psn_") => {}
                x => return Err(format!("option inconnue : {x}")),
            }
        }
        if !url.ends_with('/') {
            url.push('/');
        }
        let ruffle = match ruffle {
            Some(r) => r,
            None => {
                // Dans EXio.app : Contents/MacOS/exio-launcher a cote de Contents/MacOS/ruffle
                let moi = std::env::current_exe().map_err(|e| e.to_string())?;
                let nom = if cfg!(windows) { "ruffle.exe" } else { "ruffle" };
                moi.parent().ok_or("dossier du launcher introuvable")?.join(nom)
            }
        };
        Ok(Config { url, donnees, ruffle, sans_maj })
    }

    pub fn dossier_client(&self) -> PathBuf {
        self.donnees.join("client")
    }
}

/// Ce que le launcher est en train de faire, partage entre le travail de fond et la fenetre.
#[derive(Clone, PartialEq)]
pub enum Etape {
    Manifeste,
    Verification { fait: usize, total: usize },
    Telechargement { octets: u64, total: u64, fichiers: usize, sur: usize },
    Lancement,
    EnJeu,
    Erreur(String),
}

type Partage = Arc<Mutex<Etape>>;

fn poser(etat: &Partage, e: Etape) {
    *etat.lock().unwrap() = e;
}

/// Mise a jour, serveur local et lancement du jeu, dans un fil a part.
fn travail(cfg: Config, etat: Partage, jeu: Arc<Mutex<Option<Child>>>) {
    let r = (|| -> Result<(), String> {
        if !cfg.sans_maj {
            maj::mettre_a_jour(&cfg, &etat)?;
        }
        poser(&etat, Etape::Lancement);
        let client = cfg.dossier_client();
        if !client.join("preloader.swf").is_file() {
            return Err("le client n'est pas installe (preloader.swf manquant)".into());
        }
        let port = serveur::demarrer(client.clone()).map_err(|e| format!("serveur local : {e}"))?;
        let enfant = lancer_ruffle(&cfg, port, &client)?;
        *jeu.lock().unwrap() = Some(enfant);
        poser(&etat, Etape::EnJeu);
        Ok(())
    })();
    if let Err(e) = r {
        poser(&etat, Etape::Erreur(e));
    }
}

fn lancer_ruffle(cfg: &Config, port: u16, client: &std::path::Path) -> Result<Child, String> {
    if !cfg.ruffle.is_file() {
        return Err(format!("Ruffle introuvable : {}", cfg.ruffle.display()));
    }
    let d = &cfg.donnees;
    for sous in ["ruffle", "sauvegardes", "cache"] {
        std::fs::create_dir_all(d.join(sous)).map_err(|e| e.to_string())?;
    }
    let mut miroir = std::ffi::OsString::from(format!("http://127.0.0.1:{port}/="));
    miroir.push(client);
    Command::new(&cfg.ruffle)
        .arg("--config").arg(d.join("ruffle"))
        .arg("--save-directory").arg(d.join("sauvegardes"))
        .arg("--cache-directory").arg(d.join("cache"))
        .args(["--storage", "disk"])
        .args(["--tcp-connections", "allow"])
        .args(["--filesystem-access-mode", "allow"])
        .args(["--open-url-mode", "confirm"])
        .args(["--width", "1100", "--height", "800"])
        // Accessoires des personnages : charges pendant l'ecran de connexion (60 fichiers).
        .args(["--preload-import", "clips/sprites/accessories/accessories.swf"])
        // Les fichiers du client sont lus sur le disque, sans passer par le serveur local.
        .arg("--local-mirror").arg(miroir)
        .arg(format!("http://127.0.0.1:{port}/preloader.swf"))
        .spawn()
        .map_err(|e| format!("impossible de lancer Ruffle : {e}"))
}

struct Fenetre {
    cfg: Config,
    etat: Partage,
    jeu: Arc<Mutex<Option<Child>>>,
}

impl Fenetre {
    fn demarrer(&self) {
        poser(&self.etat, Etape::Manifeste);
        let (cfg, etat, jeu) = (self.cfg.clone(), self.etat.clone(), self.jeu.clone());
        std::thread::spawn(move || travail(cfg, etat, jeu));
    }
}

fn mo(o: u64) -> String {
    format!("{:.1} Mo", o as f64 / 1_048_576.0)
}

impl eframe::App for Fenetre {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let etape = self.etat.lock().unwrap().clone();
        if etape == Etape::EnJeu {
            // Le jeu est ouvert : la fenetre du launcher se ferme, le serveur local reste actif.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(14.0);
                ui.heading("EXio Retro");
                ui.add_space(16.0);
                let (texte, progres) = match &etape {
                    Etape::Manifeste => ("Recherche des mises a jour...".to_string(), None),
                    Etape::Verification { fait, total } => (
                        format!("Verification des fichiers : {fait} / {total}"),
                        Some(*fait as f32 / (*total).max(1) as f32),
                    ),
                    Etape::Telechargement { octets, total, fichiers, sur } => (
                        format!("Telechargement : {} / {} ({fichiers} / {sur} fichiers)", mo(*octets), mo(*total)),
                        Some(*octets as f32 / (*total).max(1) as f32),
                    ),
                    Etape::Lancement => ("Lancement du jeu...".to_string(), None),
                    Etape::EnJeu => ("Bon jeu !".to_string(), None),
                    Etape::Erreur(e) => (format!("Erreur : {e}"), None),
                };
                ui.label(texte);
                ui.add_space(8.0);
                if let Some(p) = progres {
                    ui.add(egui::ProgressBar::new(p).show_percentage());
                }
                if matches!(etape, Etape::Erreur(_)) {
                    ui.add_space(8.0);
                    if ui.button("Reessayer").clicked() {
                        self.demarrer();
                    }
                }
            });
        });
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

fn main() {
    let cfg = match Config::lire() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("EXio : {e}");
            std::process::exit(2);
        }
    };
    let jeu: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let fenetre = Fenetre { cfg, etat: Arc::new(Mutex::new(Etape::Manifeste)), jeu: jeu.clone() };
    fenetre.demarrer();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("EXio Retro")
            .with_inner_size([460.0, 190.0])
            .with_resizable(false),
        ..Default::default()
    };
    let _ = eframe::run_native("EXio Retro", options, Box::new(|_cc| Ok(Box::new(fenetre))));

    // Fenetre fermee : si le jeu tourne, on reste en vie (serveur local) jusqu'a sa fermeture.
    let enfant = jeu.lock().unwrap().take();
    if let Some(mut enfant) = enfant {
        let _ = enfant.wait();
    }
}
