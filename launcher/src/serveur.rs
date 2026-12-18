//! Petit serveur http local, en lecture seule, pour le dossier du client.
//! Le loader d'EXio refuse de tourner en `file://` (bac a sable Flash) : il lui faut une adresse http.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};

/// Port habituel (les sauvegardes du jeu ne dependent pas du port, mais un port fixe evite les surprises).
const PORT: u16 = 8377;

/// Demarre le serveur dans un fil a part et renvoie le port ecoute.
pub fn demarrer(racine: PathBuf) -> std::io::Result<u16> {
    let ecoute = TcpListener::bind(("127.0.0.1", PORT)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    let port = ecoute.local_addr()?.port();
    std::thread::spawn(move || {
        for flux in ecoute.incoming().flatten() {
            let racine = racine.clone();
            std::thread::spawn(move || {
                let _ = servir(flux, &racine);
            });
        }
    });
    Ok(port)
}

fn servir(mut flux: TcpStream, racine: &Path) -> std::io::Result<()> {
    flux.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut lecteur = BufReader::new(flux.try_clone()?);
    let mut ligne = String::new();
    lecteur.read_line(&mut ligne)?;
    // On lit (et ignore) les en-tetes jusqu'a la ligne vide.
    loop {
        let mut h = String::new();
        if lecteur.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
    }
    let mut morceaux = ligne.split_whitespace();
    let methode = morceaux.next().unwrap_or("");
    let cible = morceaux.next().unwrap_or("/");
    if methode != "GET" && methode != "HEAD" {
        return repondre(&mut flux, 405, "text/plain", b"", methode == "HEAD");
    }
    let chemin = cible.split(['?', '#']).next().unwrap_or("/");
    let Some(fichier) = resoudre(racine, chemin) else {
        return repondre(&mut flux, 404, "text/plain", b"introuvable", methode == "HEAD");
    };
    match std::fs::File::open(&fichier) {
        Ok(mut f) => {
            let mut corps = Vec::new();
            f.read_to_end(&mut corps)?;
            repondre(&mut flux, 200, type_mime(&fichier), &corps, methode == "HEAD")
        }
        Err(_) => repondre(&mut flux, 404, "text/plain", b"introuvable", methode == "HEAD"),
    }
}

/// Transforme `/clips/a%20b.swf` en fichier du client, sans jamais sortir du dossier.
fn resoudre(racine: &Path, chemin: &str) -> Option<PathBuf> {
    let decode = decoder(chemin)?;
    let relatif = Path::new(decode.trim_start_matches('/'));
    let mut resultat = racine.to_path_buf();
    for c in relatif.components() {
        match c {
            Component::Normal(n) => resultat.push(n),
            Component::CurDir => {}
            _ => return None,
        }
    }
    resultat.is_file().then_some(resultat)
}

fn decoder(s: &str) -> Option<String> {
    let o = s.as_bytes();
    let mut sortie = Vec::with_capacity(o.len());
    let mut i = 0;
    while i < o.len() {
        if o[i] == b'%' && i + 2 < o.len() {
            let h = std::str::from_utf8(&o[i + 1..i + 3]).ok()?;
            sortie.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            sortie.push(o[i]);
            i += 1;
        }
    }
    String::from_utf8(sortie).ok()
}

fn type_mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("swf") => "application/x-shockwave-flash",
        Some("xml") => "text/xml; charset=utf-8",
        Some("txt") | Some("dat") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("json") => "application/json",
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        _ => "application/octet-stream",
    }
}

fn repondre(flux: &mut TcpStream, code: u16, mime: &str, corps: &[u8], tete: bool) -> std::io::Result<()> {
    let texte = match code {
        200 => "OK",
        404 => "Not Found",
        _ => "Method Not Allowed",
    };
    let entete = format!(
        "HTTP/1.1 {code} {texte}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        corps.len()
    );
    flux.write_all(entete.as_bytes())?;
    if !tete {
        flux.write_all(corps)?;
    }
    flux.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodage_et_securite() {
        assert_eq!(decoder("/a%20b.swf").as_deref(), Some("/a b.swf"));
        assert_eq!(decoder("/x%2").as_deref(), Some("/x%2"));
        let r = std::env::temp_dir();
        assert!(resoudre(&r, "/../secret").is_none());
        assert!(resoudre(&r, "/%2e%2e/secret").is_none());
    }
}
