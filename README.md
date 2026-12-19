# EXio Retro pour Mac

Launcher macOS d'EXio Retro (Dofus Retro privé), basé sur [Ruffle](https://ruffle.rs).

- `launcher/` : petit launcher en Rust. Il met à jour le client depuis le manifeste public, sert le
  dossier en http sur 127.0.0.1 (le client refuse `file://`), puis lance Ruffle sur `preloader.swf`.
- `ruffle-exio.patch` : correctif de Ruffle (`nightly-2026-12-17`) pour les bibliothèques partagées
  (`ImportAssets`) utilisées par le client :
  1. tous les exports d'une bibliothèque importée sont accessibles depuis l'importeur, comme dans Flash ;
  2. une bibliothèque qui en importe d'autres (relais) attend la fin de ses propres imports ;
  3. une bibliothèque déjà chargée est réutilisée au lieu d'être rechargée à chaque import ;
  4. `attachMovie` cherche aussi dans les films des clips parents ;
  5. la lecture ne s'interrompt après un import que si un chargement est vraiment en attente ;
  6. fluidité : ramasse-miettes étalé sur plusieurs images, tableaux et propriétés AVM1 plus rapides, mimalloc ;
  7. clips dupliqués : leurs gestionnaires de construction sont rejoués (montures) ;
  8. le clic droit appelle `onSelect` même quand le menu est masqué ;
  9. pas de rattrapage de plusieurs images pendant un chargement (taille des icônes) ;
  10. options `--preload-import` et `--local-mirror`, utilisées par le launcher pour une connexion plus rapide.
- `.github/workflows/mac.yml` : fabrique `EXio-Retro-mac.dmg` (universel Apple + Intel) sur les Mac de GitHub.

Le launcher fonctionne aussi sous Windows pour les essais :
`exio-launcher.exe --donnees <dossier> --ruffle <ruffle.exe>`.
