<p align="center"><img src="data/icons/hicolor/128x128/apps/io.github.wallora.Wallora.png" width="96" alt=""></p>

# Wallora — fonds d'écran animés pour Linux

**Wallora** affiche des fonds d'écran animés sur le bureau Linux, y compris les **fonds scène,
vidéo et image du Workshop Steam de Wallpaper Engine**. Écrit en Rust, il dessine chaque fond
directement sur la carte graphique (wgpu / Vulkan), avec ses effets, particules, marionnettes,
scripts, visualiseurs audio et réglages.

[English](README.md)

> **État : début de développement.** Beaucoup de scènes fonctionnent déjà ; il manque encore
> des fonctions (scènes 3D, maillages créés par script, sons des scènes). Pas encore empaqueté.

## Fonctions

- **Wayland natif** : GNOME grâce à l'extension fournie ; compositeurs avec layer-shell
  (niri, Sway, Hyprland, KDE Plasma). Secours X11.
- **Plusieurs écrans** : une fenêtre par écran, à sa propre résolution et fréquence (jusqu'à
  240 Hz), jamais au-dessus.
- **Pause intelligente** : derrière les fenêtres agrandies ou en plein écran, pendant les jeux
  (GameMode), par application, et quand les écrans dorment — les mêmes règles que Wallpaper Engine.
- **Réglages des fonds** : les options de chaque fond (couleurs, curseurs, cases, listes) dans
  une appli GTK 4 / libadwaita, appliquées en direct.
- **Préréglages de qualité** : de Basse (10 i/s) à Ultra (30 i/s), plus MAX jusqu'à 240 i/s.
- **Workshop** : lit les fonds que Steam a téléchargés pour Wallpaper Engine. Depuis l'appli :
  s'abonner ou se désabonner (par le client Steam lancé), chercher une collection ou un fond
  par son numéro ou son adresse, et télécharger les abonnements ou une collection entière avec
  steamcmd dans le dossier de Wallora, avec une limite de débit.
- **Compte Steam** : proposé une fois au premier lancement de Wallora, puis dans Réglages →
  Steam. Une seule connexion depuis l'appli. Ton mot de passe est donné à
  steamcmd seulement et Wallora ne l'enregistre jamais ; steamcmd garde la clé de session que
  Steam lui remet, dans un dossier que seul ton compte utilisateur peut lire : les
  téléchargements suivants ne le redemandent plus. « Se déconnecter » l'efface. Si steamcmd
  manque, les commandes d'installation pour ta distribution sont données au même endroit.
- **Onglet Workshop** : à côté de la bibliothèque, avec la même présentation et les filtres
  de Wallpaper Engine dans un panneau latéral : afficher seulement (approuvés, réactifs au son,
  personnalisables, HDR…), type, catégorie, classement d'âge, résolution et genre. Ordres :
  populaires aujourd'hui, cette semaine, ce mois ou cette année, plus récents, mis à jour,
  plus d'abonnés, mieux notés. Les filtres sont gardés. Recherche page
  par page, avec les aperçus ; s'abonner, télécharger ou ranger un fond dans une collection
  depuis cette page. Il faut le client Steam lancé. Seul le début de chaque aperçu animé est
  téléchargé (128 Ko au plus).
- **Collections** : tes propres ensembles de fonds, avec un nom, à choisir dans le menu de la
  bibliothèque. Clic droit sur un fond pour le ranger, l'appliquer, ouvrir son dossier ou sa
  page du Workshop, ou supprimer un téléchargement (après confirmation). Une collection du
  Workshop peut être gardée comme collection locale. Tout reste local : rien n'est publié sur Steam.
- **Contenu mature** : les fonds que leur auteur a classés « Sensible » ou « Mature » sont masqués
  par défaut ; les Réglages permettent de les lister, avec des aperçus floutés si tu veux.

## Prérequis

- Linux avec un pilote graphique Vulkan (Mesa RADV, ANV, NVIDIA).
- **Wallpaper Engine sur Steam** pour les fonds du Workshop : le Workshop n'est ouvert qu'à ses
  propriétaires, et les scènes utilisent les shaders livrés avec lui.
- GNOME 48–51 (avec l'extension) ou un compositeur Wayland avec layer-shell.

## Compiler

```sh
cargo build --release
```

Programmes : `wallora-app` (bibliothèque et réglages), `wallora-view` (lecteur, GNOME et X11),
`wallora-wayland` (lecteur, layer-shell).

## Base de test (testeurs)

`tools/download-test-base.sh` télécharge les fonds qui servent à vérifier le moteur (188, 3,2 Go, plus
53 en option choisis par le développeur, 2,9 Go ; tous classés « Everyone »). Il faut un compte Steam qui possède la licence Wallpaper Engine (Steam l'exige ; sans compte, refusé),
mais pas besoin de l'installer ni de le lancer : le script récupère aussi ses fichiers communs par steamcmd
s'ils manquent ; le script installe steamcmd (l'outil de Valve) s'il manque, et ton mot de passe
se tape dans steamcmd, jamais dans le script. Ensuite, choisis « Base de test » en haut de la bibliothèque.
`--uninstall` l'enlève, `--help` liste les options.

## Mentions légales

Wallora est un projet indépendant et libre sous licence **GPL-3.0-or-later**. Il n'est ni affilié,
ni soutenu, ni lié à Wallpaper Engine, Kristjan Skutta ou Valve. Il ne contient aucun code ni
fichier de Wallpaper Engine : il lit les fichiers installés par la copie de l'utilisateur.
Wallpaper Engine et Steam sont des marques de leurs propriétaires.
