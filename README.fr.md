<p align="center"><img src="data/icons/hicolor/128x128/apps/io.github.wallora.Wallora.png" width="96" alt=""></p>

# Wallora — fonds d'écran animés pour Linux

**Wallora** affiche des fonds d'écran animés sur le bureau Linux, y compris les **fonds scène,
vidéo et image du Workshop Steam de Wallpaper Engine**. Écrit en Rust, il dessine chaque fond
directement sur la carte graphique (wgpu / Vulkan), avec ses effets, particules, marionnettes,
scripts, visualiseurs audio et réglages.

[English](README.md)

---

## 🐞 À lire en premier : ce sont vos signalements qui font avancer Wallora

> **Wallora reconstruit tout un moteur de fonds d'écran, sans son code source.** Chaque fond du
> Workshop utilise son propre mélange d'effets, de marionnettes, de scripts, de vidéos et
> d'astuces, et il en existe des centaines de milliers. Personne ne peut tous les tester. Chaque
> fond qui s'affiche mal et qui est signalé, c'est une réparation **pour tout le monde**. C'est un
> travail long et difficile : plus il y a de retours, plus l'appli s'améliore vite.
> **Merci de prendre deux minutes.**

Deux façons de signaler, au choix. Les deux sont faites pour les débutants.

### Méthode A : à la main, en 3 étapes (2 minutes)

**1. Marquer le fond.** Clique sur le fond qui s'affiche mal, puis coche
**« Il y a un souci »** dans le panneau de droite (encadrés en rouge sur les captures).

![Étape 1 : choisir le fond, cocher « Il y a un souci »](docs/images/report-1-mark-fr.png)

Chaque fond coché part dans **« À signaler »** (le menu à côté de « Bibliothèque », en haut à
gauche), et n'apparaît plus ailleurs en attendant. Décoche-le quand il est réparé : il revient là où il était (bibliothèque,
base de test, tes collections).

![La liste « À signaler », choisie dans le menu en haut à gauche](docs/images/report-2-list-fr.png)

**2. Créer le rapport complet.** Applique chaque fond marqué et laisse-le tourner une minute (le
rapport contient alors tes écrans et la vitesse mesurée). Reviens dans **« À signaler »** et clique
sur **« Créer le rapport »** : un seul rapport pour tous les fonds de la liste, ta machine écrite
une seule fois. Chaque fond commence par ce que Wallora a repéré lui-même (les causes probables).

![Étape 2 : « Créer le rapport » dans « À signaler »](docs/images/report-3-open-fr.png)

Puis **« Copier le rapport »**. Il contient ton processeur, ta carte graphique, ton système et tes
écrans, mais ni ton nom, ni celui de la machine, ni tes dossiers, ni ton compte Steam, ni la liste
de tes fonds. Relis-le quand même avant de le partager.

![Étape 2 : « Copier le rapport »](docs/images/report-4-copy-fr.png)

**3. Poster le problème.** Ouvre **[un nouveau signalement](https://github.com/alphaziod/wallora/issues/new?template=wallpaper-bug.md)**, puis :

- dis avec tes mots ce qui cloche (noir, mal placé, figé, mauvaises couleurs, lent…) ;
- **ajoute une capture d'écran ou une courte vidéo du bug** : ça aide énormément, souvent plus
  que le texte (glisse le fichier dans la zone de texte) ;
- colle le rapport (Ctrl+V) à l'endroit indiqué, et envoie.

### Méthode B : avec un assistant IA (pour les curieux)

Si tu utilises un assistant de code (Claude Code, Codex, Cursor…), il peut chercher la cause
lui-même et écrire un rapport bien plus précis. Donne-lui d'abord ce fichier à lire :
**[docs/agent-bug-hunt.md](docs/agent-bug-hunt.md)** (en anglais, c'est fait pour lui). Il y
trouve comment marche Wallora, comment tester un fond dans un terminal **sans ouvrir l'appli**,
les causes déjà connues (pour ne pas brûler tes jetons à les retrouver), quand s'arrêter et le
rapport à écrire. Poste ensuite ce rapport comme à l'étape 3, **avec ta capture d'écran**.

---

> **État : alpha (V0.23a).** Beaucoup de scènes fonctionnent déjà. **Les scènes 3D ne peuvent pas
> encore fonctionner à 100 %** : les modèles, les lumières, les ombres et les particules en 3D sont
> dessinés, mais ils ont été écrits sans vrai fond 3D pour les vérifier, donc la caméra, les
> lumières ou les matériaux peuvent être faux. **Les signalements de fonds 3D sont les bienvenus** :
> chacun montre ce que le vrai moteur attend. Il manque encore les maillages créés par script et
> les sons des scènes. Voir l'encadré ci-dessus pour signaler ce qui s'affiche mal.

## Fonctions

- **Types de fonds** : scènes (2D et 3D, avec cartes de normales et modèles animés MDLV0013),
  vidéos, et fonds Web locaux (HTML, CSS et JavaScript en 1280 × 720, isolés, sans réseau, sans
  son ni appels propres à Wallpaper Engine ; ils demandent Bubblewrap, xvfb-run, Xauth, Python 3
  avec PyGObject et Cairo, GTK 3 et WebKitGTK 4.1).
- **Wayland natif** : GNOME grâce à l'extension fournie ; compositeurs avec layer-shell
  (niri, Sway, Hyprland, KDE Plasma). Secours X11.
- **Plusieurs écrans** : une fenêtre par écran, à sa propre résolution et fréquence (jusqu'à
  240 Hz), jamais au-dessus.
- **Pause intelligente** : tant que le fond peut se voir, il tourne ; pause seulement derrière une
  fenêtre plein écran qui couvre son écran, pendant les jeux (GameMode), et quand les écrans dorment.
- **Réglages des fonds** : les options de chaque fond (couleurs, curseurs, cases, listes) dans
  une appli GTK 4 / libadwaita, appliquées en direct.
- **Préréglages de qualité** : de Basse (10 i/s) à Ultra (30 i/s), plus MAX jusqu'à 240 i/s. Une
  image qui ne bouge pas n'est plus redessinée : elle ne coûte rien tant qu'elle reste immobile.
- **Son** : les sons des scènes et la piste son des vidéos, avec un interrupteur par fond, un
  volume général et la sourdine ; ils gardent leur place pendant la pause.
- **Mise à jour en un clic** : « Mettre à jour » télécharge la nouvelle AppImage, la vérifie avec
  la somme SHA-256 de GitHub, pointe les lanceurs de l'appli dessus et redémarre. Réglages →
  Mises à jour permet de revenir à la version précédente. Pareil depuis une version compilée.
- **Mode safe** (Réglages → Bibliothèque) : un seul interrupteur pour le travail, l'école ou un
  écran partagé. La bibliothèque, le Workshop, les collections, la rotation et les raccourcis
  s'en tiennent aux fonds tout public ; un clic droit écarte un fond qui ne convient pas.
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

La suite : [ROADMAP.fr.md](ROADMAP.fr.md).

## Raccourcis

Sous X11 natif, choisis tes touches dans **Raccourcis**. Wallora réserve uniquement les combinaisons choisies.
Un utilitaire suit les changements et démarre à la connexion, indépendamment du fond. Efface toutes les touches pour l’arrêter.
Sous GNOME, Wallora utilise les raccourcis du bureau. Le service de notifications affiche brièvement le résultat.

## Extension GNOME

Si l’extension manque ou doit être mise à jour, ouvre les **Réglages** depuis le bandeau. Déplie **Extension GNOME de Wallora** pour l’installer ou la mettre à jour. Déconnecte-toi puis reconnecte-toi pour la charger. Après une mise à jour, tu peux restaurer la version précédente au même endroit.

Par défaut, le fond se met en pause sur l’écran où la fenêtre au premier plan est agrandie et couvre la zone de travail. Une petite fenêtre au-dessus ou la vue d’ensemble relance la lecture. Tes réglages explicites de lecture restent prioritaires.

## Affichage par écran

Sélectionne un écran dans la bibliothèque, ouvre son mode d’affichage puis clique sur **Appliquer**. **Remplir** utilise le cadrage mémorisé. **Ajuster** montre toute l’image avec des bandes floutées ou une couleur au choix. **Étirer** occupe tout l’écran en modifiant les proportions. **Centrer** garde la taille d’origine, avec des marges noires ou une découpe si nécessaire. Changer de mode conserve ton cadrage.

## Démarrage sans systemd

Wallora utilise le gestionnaire systemd de l’utilisateur quand il répond. Sinon, le lecteur et la rotation tournent en processus détachés. Le bouton **Arrêter** et `wallora-app --stop` restent disponibles. L’arrêt sécurisé nécessite la prise en charge de pidfd par Linux. En cas de plantage, Wallora relance le lecteur après trois secondes, dans la limite de dix démarrages en quatre minutes. Au démarrage de la session, l’entrée XDG autostart lance le dernier fond.

Pour tester le mode détaché, définis `WALLORA_NO_SYSTEMD=1` au lancement et à l’arrêt. Wallora place les fichiers PID et les verrous dans `$XDG_RUNTIME_DIR` ou, à défaut, dans un dossier privé `wallora/runtime` du cache.

## Heure et application au premier plan

Dans **Rotation**, choisis un écran puis déplie **Heure ou application**. Indique une plage d’heures locales entières, même à cheval sur minuit, ou le nom exact de l’exécutable ou de l’application. Choisis un fond pour chaque cas. **Enregistrer la règle** active le démarrage avec la session et suspend la minuterie de cet écran. Enregistre **Sans règle** pour la reprendre. La détection utilise GNOME avec l’extension, niri, Sway, Hyprland, KDE Plasma 6 ou X11 natif. Si elle ne répond plus, le fond courant reste affiché.

## Profils Travail, Jeu et Nuit

Choisis les fonds et les réglages de lecture souhaités. Dans **Raccourcis → Profils**, clique sur **Mémoriser** pour remplacer un des trois profils. Utilise **Appliquer** ou attribue un raccourci pour le rappeler. Chaque profil garde le fond principal, les affectations et modes par écran, les rotations, les règles horaires et par application, la qualité, le son et les réglages de lecture. Le contenu des collections et les préférences de la bibliothèque restent indépendants. Quitte le mode présentable avant de changer de profil.

## Filtre d’orientation

Choisis **Portrait** ou **Paysage** à côté de la recherche locale. Wallora lit les dimensions de la scène ou de la vidéo en arrière-plan, puis celles de l’aperçu si nécessaire. Les fonds carrés ou de taille inconnue restent visibles dans **Toutes les orientations**. Actualise la bibliothèque pour relire les fichiers modifiés.

## Mode présentable

Dans **Raccourcis**, choisis un fond tout public par écran ou garde le choix automatique dans la collection. Utilise **Basculer** ou attribue un raccourci pour un écran ou pour tous. Une deuxième bascule restaure les fonds et reprend leurs minuteries. Désactive le mode global avant de basculer un seul écran.

## Rotation

Dans **Rotation**, choisis un écran, une collection locale et un délai de 1 à 1 440 minutes, puis **Appliquer**.
Les écrans d’une même collection partagent le délai et l’ordre de lecture. **Aléatoire** joue tous les fonds
avant de les mélanger à nouveau, sans répéter le dernier si un autre choix existe. **Liste** se lit dans les deux sens.
Choisis **Fond unique** puis **Appliquer** pour arrêter le minuteur de cet écran.
**★ Favoris** est proposé comme une collection : les fonds étoilés tournent, sans collection à créer.

La rotation active le démarrage avec la session. Le service utilisateur continue après la fermeture de la fenêtre.
**Pause** fige le temps restant. **Fond précédent** et **Fond suivant** parcourent l’historique de chaque écran.
Sur un fond horizontal, **Cadrage vertical…** permet de préparer une zone portrait avant de l’appliquer.

## Journal

L'onglet **Journal** dit ce que Wallora a fait et pourquoi, une ligne par événement : fonds lancés
et arrêtés, rotation et changements selon l'heure ou l'appli, raccourcis, profils, extension GNOME,
mises à jour, erreurs et plantages. Tous les programmes de Wallora y écrivent (la fenêtre, la
minuterie de rotation, les raccourcis). Le fichier est `~/.local/state/wallora/journal.log`, gardé
sous 1 Mo (la partie précédente est `journal.old.log`) ; le dossier personnel y est écrit `~`. Le
même onglet montre le journal du lecteur du fond. Un rapport de problème se termine par les
40 dernières lignes du journal, les autres fonds et les noms des collections masqués.

## Testé sur

| Bureau | Serveur d'affichage | Lecteur |
| --- | --- | --- |
| GNOME (avec l'extension Wallora) | Wayland | `wallora-view --gnome` |
| niri | Wayland | `wallora-wayland` (layer-shell) |
| Openbox | X11 | `wallora-view --desktop` |

**KDE Plasma 6, Hyprland et Sway** utilisent le même lecteur layer-shell que niri. Sur ces
trois bureaux, le fond se met par défaut en pause sur l’écran où la fenêtre au premier plan
couvre la zone de travail. Wallora interroge Sway et Hyprland par leurs sockets locales.
Sous Plasma, il charge un script KWin temporaire par D-Bus. Si le bureau ne répond plus, la
lecture continue et le changement selon l’appli active attend. Tests sur écrans virtuels.

Dans **Raccourcis**, choisis tes touches. Copie les lignes Sway dans `~/.config/sway/config`
puis recharge la configuration. Sous Hyprland, copie le bloc correspondant à `hyprland.lua`
ou `hyprland.conf`. Sous Plasma, colle chaque commande séparément dans **Configuration du
système › Clavier › Raccourcis** et associe les touches indiquées.

Cartes graphiques testées :

| Carte | Pilote | Testée avec |
| --- | --- | --- |
| **AMD Radeon RX 9060 XT** | Mesa (RADV pour Vulkan, radeonsi pour OpenGL) | les trois bureaux ci-dessus |
| **NVIDIA GeForce GTX 1070** (portable) | NVIDIA 580, Vulkan | niri sur openSUSE Tumbleweed, deux écrans 1080p : scènes et vidéos, décodées par la carte |

OpenGL sur NVIDIA et les cartes Intel n'ont pas encore été testés : les retours sont les bienvenus.

Wallora dessine avec wgpu, en Vulkan par défaut et en OpenGL en secours ou au choix
(Réglages → Lecture → Qualité → Moteur de rendu). Un rendu CUDA pourrait être ajouté si
quelqu'un l'écrit proprement : les contributions sont les bienvenues.

## Prérequis

- Linux avec un pilote graphique Vulkan ou OpenGL (Mesa RADV, ANV, radeonsi, iris, NVIDIA).
- **Wallpaper Engine sur Steam** pour les fonds du Workshop : le Workshop n'est ouvert qu'à ses
  propriétaires, et les scènes utilisent les shaders livrés avec lui. Réglages → « Copier dans
  Wallora » garde une copie de ces fichiers (environ 85 Mo) pour Wallora seul : Wallpaper Engine
  peut ensuite être désinstallé.
- GNOME 48–51 (avec l'extension) ou un compositeur Wayland avec layer-shell.

## Compiler

```sh
cargo build --release
```

Programmes : `wallora-app` (bibliothèque et réglages), `wallora-view` (lecteur, GNOME et X11),
`wallora-wayland` (lecteur, layer-shell).

## Base de test (testeurs)

`tools/download-test-base.sh` télécharge les fonds qui servent à vérifier le moteur (199, 3,4 Go). Il faut un compte Steam qui possède la licence Wallpaper Engine (Steam l'exige ; sans compte, refusé),
mais pas besoin de l'installer ni de le lancer : le script récupère aussi ses fichiers communs par steamcmd
s'ils manquent ; le script installe steamcmd (l'outil de Valve) s'il manque, et ton mot de passe
se tape dans steamcmd, jamais dans le script. Ensuite, choisis « Base de test » en haut de la bibliothèque.
`--uninstall` l'enlève, `--help` liste les options.

Quels fonds se lisent, et à quel point : la [liste de compatibilité](docs/compatibility.fr.md). Les
corrections sont bienvenues en pull request.

## Développé avec l'IA

Wallora est développé avec l'aide de quatre assistants IA :

- **MiniMax**
- **Codex**
- **Claude**
- **Zcode**

## Mentions légales

Wallora est un projet indépendant et libre sous licence **GPL-3.0-or-later**. Il n'est ni affilié,
ni soutenu, ni lié à Wallpaper Engine, Kristjan Skutta ou Valve. Il ne contient aucun code ni
fichier de Wallpaper Engine : il lit les fichiers installés par la copie de l'utilisateur.
Wallpaper Engine et Steam sont des marques de leurs propriétaires.

Wallora n'est ni affilié, ni soutenu, ni lié à Arch Linux. L'icône représente Arch-chan, un
personnage créé par des fans, simplement parce que le développeur l'aime bien. Arch Linux et le
logo Arch Linux sont des marques de leurs propriétaires.
