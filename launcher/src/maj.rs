//! Mise a jour du client a partir du manifeste public (le meme que celui du launcher Windows).
//! Format : {"version": "...", "files": [["chemin", taille, "md5"], ...]}, fichiers sous `files/<chemin>`.
//! Seul le dossier `resources/app/retroclient/` sert sous Mac (le reste est la coquille Windows).
use crate::{poser, Config, Etape, Partage, VERSION};
use md5::{Digest, Md5};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

const PREFIXE: &str = "resources/app/retroclient/";
const FILS: usize = 6;

struct Fichier {
    chemin: String,
    taille: u64,
    md5: String,
}

/// Fichiers de la coquille Windows, inutiles sous Mac.
fn inutile(rel: &str) -> bool {
    let bas = rel.to_ascii_lowercase();
    bas.ends_with(".exe") || bas.ends_with(".dll") || bas.ends_with(".fla")
}

pub fn mettre_a_jour(cfg: &Config, etat: &Partage) -> Result<(), String> {
    let http = reqwest::blocking::Client::builder()
        .user_agent(format!("EXio-Launcher-Mac/{VERSION}"))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    poser(etat, Etape::Manifeste);
    let horodatage = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let texte = http
        .get(format!("{}manifest.json?t={horodatage}", cfg.url))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("manifeste illisible ({e}). Verifie ta connexion internet."))?;
    let manifeste: serde_json::Value = serde_json::from_str(&texte).map_err(|e| format!("manifeste invalide : {e}"))?;
    let liste = manifeste["files"].as_array().ok_or("manifeste sans liste de fichiers")?;
    let mut fichiers = Vec::new();
    for f in liste {
        let (Some(p), Some(s), Some(h)) = (f[0].as_str(), f[1].as_u64(), f[2].as_str()) else {
            continue;
        };
        if let Some(rel) = p.strip_prefix(PREFIXE) {
            if !inutile(rel) && !rel.is_empty() {
                fichiers.push(Fichier { chemin: rel.to_string(), taille: s, md5: h.to_ascii_lowercase() });
            }
        }
    }
    if fichiers.is_empty() {
        return Err("le manifeste ne contient aucun fichier du client".into());
    }

    let client = cfg.dossier_client();
    let fichier_cache = cfg.donnees.join("empreintes.json");
    let mut cache = lire_cache(&fichier_cache);
    let mut a_telecharger = Vec::new();
    let total_fichiers = fichiers.len();
    for (i, f) in fichiers.into_iter().enumerate() {
        if i % 200 == 0 {
            poser(etat, Etape::Verification { fait: i, total: total_fichiers });
        }
        let local = chemin_local(&client, &f.chemin);
        if empreinte(&local, &f.chemin, f.taille, &mut cache).as_deref() != Some(f.md5.as_str()) {
            a_telecharger.push(f);
        }
    }
    ecrire_cache(&fichier_cache, &cache);

    if !a_telecharger.is_empty() {
        telecharger(cfg, &http, &client, a_telecharger, etat, &mut cache)?;
        ecrire_cache(&fichier_cache, &cache);
    }
    Ok(())
}

fn chemin_local(client: &Path, rel: &str) -> PathBuf {
    let mut p = client.to_path_buf();
    for morceau in rel.split('/') {
        if !morceau.is_empty() && morceau != "." && morceau != ".." {
            p.push(morceau);
        }
    }
    p
}

/// md5 du fichier local, avec un cache (taille + date) pour ne pas tout relire a chaque lancement.
fn empreinte(local: &Path, rel: &str, taille: u64, cache: &mut HashMap<String, String>) -> Option<String> {
    let meta = std::fs::metadata(local).ok()?;
    if meta.len() != taille {
        return None;
    }
    let date = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis();
    let cle = format!("{}|{date}|", meta.len());
    if let Some(c) = cache.get(rel) {
        if let Some(h) = c.strip_prefix(&cle) {
            return Some(h.to_string());
        }
    }
    let h = md5_fichier(local)?;
    cache.insert(rel.to_string(), format!("{cle}{h}"));
    Some(h)
}

fn md5_fichier(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = Md5::new();
    let mut tampon = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut tampon).ok()?;
        if n == 0 {
            break;
        }
        h.update(&tampon[..n]);
    }
    Some(hex(&h.finalize()))
}

fn hex(o: &[u8]) -> String {
    o.iter().map(|b| format!("{b:02x}")).collect()
}

/// Encode chaque morceau du chemin pour l'adresse (espaces, accents...).
fn url_chemin(rel: &str) -> String {
    rel.split('/')
        .map(|m| {
            m.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn telecharger(
    cfg: &Config,
    http: &reqwest::blocking::Client,
    client: &Path,
    liste: Vec<Fichier>,
    etat: &Partage,
    cache: &mut HashMap<String, String>,
) -> Result<(), String> {
    let total: u64 = liste.iter().map(|f| f.taille).sum();
    let sur = liste.len();
    let liste = Arc::new(liste);
    let suivant = Arc::new(AtomicUsize::new(0));
    let octets = Arc::new(AtomicU64::new(0));
    let finis = Arc::new(AtomicUsize::new(0));
    let erreurs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let faits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    poser(etat, Etape::Telechargement { octets: 0, total, fichiers: 0, sur });

    std::thread::scope(|s| {
        for _ in 0..FILS {
            let (liste, suivant, octets, finis, erreurs, faits) =
                (liste.clone(), suivant.clone(), octets.clone(), finis.clone(), erreurs.clone(), faits.clone());
            s.spawn(move || loop {
                let i = suivant.fetch_add(1, Ordering::SeqCst);
                let Some(f) = liste.get(i) else { break };
                if !erreurs.lock().unwrap().is_empty() {
                    break;
                }
                let url = format!("{}files/{}{}", cfg.url, url_chemin(PREFIXE), url_chemin(&f.chemin));
                let mut derniere = String::new();
                let mut ok = false;
                for essai in 0..3 {
                    if essai > 0 {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                    match un_fichier(http, &url, &chemin_local(client, &f.chemin), &f.md5) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(e) => derniere = e,
                    }
                }
                if ok {
                    octets.fetch_add(f.taille, Ordering::SeqCst);
                    finis.fetch_add(1, Ordering::SeqCst);
                    faits.lock().unwrap().push(f.chemin.clone());
                } else {
                    erreurs.lock().unwrap().push(format!("{} : {derniere}", f.chemin));
                }
            });
        }
        // Suivi de la progression pendant que les fils travaillent.
        while finis.load(Ordering::SeqCst) < sur && erreurs.lock().unwrap().is_empty() {
            poser(
                etat,
                Etape::Telechargement { octets: octets.load(Ordering::SeqCst), total, fichiers: finis.load(Ordering::SeqCst), sur },
            );
            std::thread::sleep(Duration::from_millis(150));
            if suivant.load(Ordering::SeqCst) >= sur + FILS {
                break;
            }
        }
    });

    // Les fichiers bien recus entrent dans le cache, meme en cas d'erreur sur d'autres.
    for rel in faits.lock().unwrap().iter() {
        let local = chemin_local(client, rel);
        if let Some(h) = md5_fichier(&local) {
            if let Ok(meta) = std::fs::metadata(&local) {
                if let Ok(date) = meta.modified().map(|d| d.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()) {
                    cache.insert(rel.clone(), format!("{}|{date}|{h}", meta.len()));
                }
            }
        }
    }
    let erreurs = erreurs.lock().unwrap();
    if let Some(e) = erreurs.first() {
        return Err(format!("telechargement interrompu : {e}"));
    }
    Ok(())
}

fn un_fichier(http: &reqwest::blocking::Client, url: &str, local: &Path, md5_attendu: &str) -> Result<(), String> {
    let octets = http
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.bytes())
        .map_err(|e| e.to_string())?;
    let mut h = Md5::new();
    h.update(&octets);
    if hex(&h.finalize()) != md5_attendu {
        return Err("fichier abime pendant le telechargement".into());
    }
    if let Some(d) = local.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // Ecriture dans un fichier temporaire puis renommage : jamais de fichier a moitie ecrit.
    let tmp = local.with_extension("exio-tmp");
    std::fs::write(&tmp, &octets).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, local).map_err(|e| e.to_string())
}

fn lire_cache(p: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn ecrire_cache(p: &Path, cache: &HashMap<String, String>) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(t) = serde_json::to_string(cache) {
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, t).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        assert_eq!(url_chemin("clips/a b/é.swf"), "clips/a%20b/%C3%A9.swf");
        assert!(inutile("Dofus.exe"));
        assert!(!inutile("loader.swf"));
        let c = chemin_local(Path::new("/x"), "../a/./b.swf");
        assert_eq!(c, Path::new("/x").join("a").join("b.swf"));
    }
}
