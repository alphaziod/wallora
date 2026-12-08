# À vérifier — compatibilité Linux

Liste vivante : chaque problème étrange ou chaque différence entre systèmes y entre dès qu'on la voit.
État : 🔴 à corriger · 🟡 contourné / à tester ailleurs · 🟢 réglé (garder pour mémoire).

## Bureaux et serveurs d'affichage
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🔴 | GNOME | Capture d'écran (outil de GNOME) : le fond Wallora n'apparaît pas, comme s'il n'existait pas (signalé 2026-12-04). Piste : les clones de fenêtres minimisées ne sont pas peints dans la capture de la scène. | Voir comment Hanabi le gère ; sinon peindre une image fixe du fond dans le fond GNOME pendant la capture. |
| 🟢 | GNOME | Pas de layer-shell → extension GNOME Wallora (fenêtres Wayland clonées dans les fonds, comme Hanabi). Validé 2026-12-04 sur GNOME 51 : fond natif, vue d'ensemble, fenêtres Wayland vues pour la pause, curseur normal. Secours X11 si l'extension est absente. | Reste : souris/parallaxe (fenêtres minimisées → pas d'événements souris, à fournir par l'extension) ; ~~winit annonce des tailles d'écran fausses~~ réglé 2026-12-04 (0d653c8) : fenêtres créées en plein écran à la taille lue chez GNOME (sinon copie de l'extension zoomée ×1,4). |
| 🟢 | GNOME | Échelle fractionnaire : Xwayland voit les écrans ×2 (Samsung 2560×1440 à 125 % → 4096×2304). Rendu 2,6× trop gros. | Réglé : vraie taille lue via mutter (`GetCurrentState`), rendu à cette taille puis étiré. GPU 19 → 15 % à 30 i/s. |
| 🟡 | GNOME | La fenêtre Xwayland reste à 4096×2304 : mutter la recompose quand même à chaque image (coût restant). | Piste : moins d'images quand rien ne bouge ; ou fenêtre plus petite étirée par mutter (à tester). |
| 🟡 | Tous (2026-12-08) | Le sweep du chantier 4 comparait le rendu aux textures du fond (anti-swap, MAE ≤ 9) mais jamais à la preview : un fond dont le paquet embarque une autre image que sa couverture passait inaperçu. Mesure brute rendu-vs-preview sur les 93 fonds locaux : distribution continue 1,5 → 170,5 (médiane 44), pas assez discriminante pour un verdict automatique. | Comparer la preview aux textures décodées du pkg (et pas seulement au rendu), à plusieurs recadrages ; revue à la main des 15 fonds ≥ 65 (le niveau du cas Muse Dash). |
| 🟡 | 3277067377 Hatsune Miku (Muse Dash) | Le fond montre le chibi-groupe Muse Dash (l'unique texture `interlude_Miku_in_Museland_3.tex` 1920×1080 du pkg, rendu ≡ texture dHash 2/64) alors que la preview officielle est un portrait close-up (MAE 65,7-76, aucune tuile commune). L'auteur a publié un paquet incohérent ; l'item a depuis été retiré de Steam (règles de contenu). Rien à corriger côté Wallora : le paquet contient un seul calque, une seule texture, et la chaîne scene→model→material→texture est cohérente. | Signaler à l'utilisateur ; le fond ne peut pas rendre un portrait qu'il ne contient pas. |
| 🟢 | GNOME (2026-12-08, mesuré) | Le changement d'écran ne panique pas : DP-2 désactivée puis réactivée via `ApplyMonitorsConfig` avec le lecteur vivant, il survit, ses fenêtres migrent et convergent (2048×1152 → 1350×2400 → 2560×1440 ; 1350×2400 → 1080×1920) et chaque écran retrouve sa couverture exacte. La panic du 07 au soir (22:55, 23:07) et celle du 08 à 03:38 sont des morts de compositeur : mutter a craché à 03:38:49 (`libmutter:ERROR:window.c:5916:meta_window_get_workspaces`, pile GJS dans l'extension de session `un-ecran@<utilisateur>` — défaut mutter/infra, pas Wallora), le socket Wayland est mort avec le shell (Discord, osu!, les portails perdent la connexion à la seconde), le lecteur en cours est mort avec (101, texte perdu, tronqué par le premier restart), et les 3 relances ont paniqué sur un texte retrouvé dans `wallora-b.log` : `main.rs:684 — event loop: Os(…WaylandError(Connection(NoCompositor)))` (winit ne trouve pas le socket, pas wgpu configure ; le texte « Surface::configure queue family » des nuits précédentes n'a jamais été récupéré). La limite de démarrage par défaut (3 en 10 s) a abandonné à 03:39:00, 9 s avant le retour du shell (03:39:09) : le fond restait mort jusqu'à l'applique suivante. 18 exit 101 depuis le 4 déc., wgpu 30.0.2 et le code identiques : préexistant, pas une régression. | Réglé (`view and app: a shell restart no longer leaves the wallpaper dead`) : le lecteur attend le socket jusqu'à 60 s avant d'échouer (`WALLORA_COMPOSITOR_WAIT` pour les tests) et l'unité accepte 10 démarrages en 4 min — le fond revient seul après un redémarrage du shell. Rouges restants hors Wallora : le crash mutter lui-même (window.c:5916 via `un-ecran@<utilisateur>`), et les warnings `Can't update stage views actor` pendant les bascules, sans effet sur le lecteur. Restent non testés : changement de résolution ou d'échelle seul de DP-2. |
| 🟢 | GNOME, session à profil dconf isolé (`DCONF_PROFILE`/`XDG_CONFIG_HOME` personnalisés) | L'image de secours de GNOME (picture-uri) vivait dans la base de la session : un ancien still restait affiché quand une copie ne suivait pas. | Le still du fond courant est écrit aussi en mode extension (`wallora-view`) ; l'écriture passe par le service dconf de la session, la lecture côté client suit le `XDG_CONFIG_HOME` du shell. |
| 🔴 | GNOME | Les fenêtres Wayland sont invisibles pour les autres programmes : une fenêtre Wayland agrandie ne met pas le fond en pause. `org.gnome.Shell.Introspect.GetWindows` refusé (AccessDenied). | Petite extension GNOME, ou mutter qui ralentit les fenêtres cachées. |
| 🟢 | GNOME | Vue d'ensemble : réglé par une image fixe du fond donnée à GNOME (`spanned`, une partie par écran) ; `wallora-view --restore-background` remet l'ancien fond. | Image refaite seulement au lancement. |
| 🟡 | GNOME (échelle fractionnaire) | Curseur au-dessus du fond plus petit, et différent selon l'écran (curseur X11 dessiné ×2 par Xwayland puis réduit par mutter). | `XCURSOR_SIZE` = taille GNOME × échelle Xwayland. À confirmer à l'œil. |
| 🟡 | niri | Vue d'ensemble : sans règle, le fond est dans la miniature et le pourtour est gris ; avec `place-within-backdrop`, le fond va dans le pourtour et la miniature devient grise. | Deuxième couche `wallora-backdrop` avec une image fixe, seule visée par la règle. |
| 🟢 | Tous (systemd) | Lancé depuis un terminal, le fond était dans le groupe systemd du terminal : fermer le terminal le tuait (`setsid` n'en sort pas). | Réglé : le lanceur passe par `systemd-run --user --unit=wallora`. |
| 🟢 | GNOME en conteneur (arch3) | Le Xwayland de mutter n'écoute que sur la socket abstraite `@/tmp/.X11-unix/X0` ; x11rb ne l'essaie pas. | `connect_abstract()` dans wallora-desktop. |
| 🟡 | GNOME | Fichier d'autorisation `.mutter-Xwaylandauth.*` : emplacement variable selon la distribution (`$XDG_RUNTIME_DIR` ou sous-dossier). | Le lanceur cherche les deux ; vérifier ailleurs. |
| 🟢 | niri | Fond par layer-shell, testé dans un niri imbriqué seulement. | Testé 2026-12-05 dans la vraie session niri 26.04 (Samsung 1.2 + Predator tourné) : les 2 écrans dessinés, au-dessus du fond de DMS. Lecteur passé en Mailbox et cadence comptée depuis le début de l'image : 27 → 54 i/s sur 麻匪. |
| 🟡 | KDE Plasma, Hyprland, Sway | layer-shell supporté, jamais testé. | Tester chacun (VM). |
| 🟡 | Openbox / X11 pur | Fenêtre « bureau » X11 : dépend du gestionnaire de fenêtres et du compositeur (picom). | Tester Openbox + picom, Xfce, i3. |
| 🟡 | Tous | Écran branché/débranché pendant que le fond tourne : les fenêtres ne sont créées qu'au démarrage. | Suivre les changements d'écrans. |

## Pause et détection
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟡 | xwayland-satellite (niri, arch3) | Les fenêtres X11 gardent leur taille et la position 0,0 même en plein écran : impossible de savoir sur quel écran est le jeu. | Contourné : « écran des jeux » = clé `gamescreen` (1, 2…) sinon écran principal de GNOME, sinon tous. Sous niri sans GNOME : pas d'écran principal → tous (à régler). |
| 🟢 | Tous | Batterie d'une souris sans fil (G903, `scope=Device`) prise pour celle d'un portable. | Réglé : les batteries d'appareils sont ignorées. |
| 🟢 | GNOME | `_NET_ACTIVE_WINDOW` pointe une fenêtre interne de mutter quand une appli Wayland a le focus. | Réglé : seules les fenêtres de la liste des programmes comptent. |
| 🟡 | Tous | Jeux Wayland natifs (osu! par ex.) : pas vus comme plein écran. Détectés seulement via GameMode. | Lancer avec `gamemoderun`, ou extension par bureau. 🟢 GNOME (extension) et niri (socket IPC `$NIRI_SOCKET` : fenêtre affichée de l'espace actif dont la tuile remplit l'écran ; vue d'ensemble = le fond tourne). Testé 2026-12-05 : pause puis reprise sur le bon écran. |
| 🟡 | niri | Pas de position de tuile dans l'IPC de cette version (`tile_pos_in_workspace_view` vide) : « plein écran » = fenêtre active de l'espace affiché + tuile de la taille de l'écran. | Utiliser la position quand niri la donne. |
| 🟡 | Sans systemd (Void, Alpine, Gentoo OpenRC) | `busctl` absent : GameMode et l'état des écrans GNOME ne sont pas lus (sans erreur visible). | Client D-Bus intégré (zbus) si besoin. |
| 🟡 | Portables | Batterie lue dans `/sys/class/power_supply`. | Tester sur un portable. |

## Rendu, GPU, médias
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟡 | Tous | Vulkan obligatoire (wgpu). Vieux GPU, NVIDIA propriétaire, portables à deux GPU : jamais testés. | Tester ; repli OpenGL de wgpu si besoin. |
| 🟡 | Tous | Programmes externes appelés : `ffmpeg`/`ffprobe` (vidéos, son d'un fichier), `parec` (son système, PulseAudio/PipeWire-pulse), `fc-match` (polices des textes), `busctl` (GameMode, GNOME). Absents = fonction coupée. | Les déclarer dans les paquets ; message clair quand l'un manque. |
| 🟡 | GNOME HDR | HDR actif sur le Samsung : couleurs du fond (surface SDR) à vérifier, risque de délavé. | Comparer HDR on/off. |
| 🟡 | Tous | Son des fonds réactifs : capture du son système via PipeWire/PulseAudio. | Tester sans PipeWire. |
| 🟡 | Flatpak | Lecture de `/proc/<gnome-shell>/environ` impossible dans le bac à sable. | Prévoir une permission ou une autre voie. |
| 🟡 | Tous | Lanceur dans l'appli (`wallora-app --apply DIR` / `--stop`, 2026-12-04) : exige **systemd** (`systemd-run --user`). | Prévoir un lancement détaché sans systemd (Void, Alpine, Gentoo OpenRC). |
| 🟡 | niri / Sway / Hyprland / KDE | Lanceur : `wallora-wayland` choisi quand GNOME ne tourne pas et que `WAYLAND_DISPLAY` existe. | 🟢 niri (2026-12-05). Reste Sway, Hyprland, KDE. Le lecteur suit maintenant les propriétés réglées dans l'appli et l'échelle de rendu, comme sous GNOME. |
| 🟡 | Tous | Dossier de Wallpaper Engine cherché dans `WALLORA_ASSETS`, puis chaque bibliothèque Steam (`steamapps/common/wallpaper_engine/assets`), puis `~/.local/share/wallora/assets`. Sans lui, seuls les fonds vidéo marchent. | Proposer le téléchargement de WE par steamcmd (`+@sSteamCmdForcePlatformType windows +app_update 431960`). |


## Scènes 3D (2026-12-06)
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟡 | Tous | Scènes en perspective (sans `orthogonalprojection`) : rien n'était dessiné (蓮之空 3800262433 : 2 calques sur 14). | Passe 3D (`scene3d.rs`) : caméra (objet caméra ou `camera` eye/center), profondeur, modèles `.mdl` fixes avec leur matériau (`generic4`), lumières directionnelles (LightingV1 généré comme le moteur), dégradé cartoon, HDR flottant + halo (`hdr_downsample` / `combine_hdr`). Scripts des matériaux de modèles, de `intensity` des lumières et des réglages généraux exécutés. Angles en degrés pour les scripts. 蓮之空 : 74 maillages, 156 scripts, 60 i/s sur niri ; écart à l'aperçu 78 → 71 (58 sans halo). |
| 🔴 | Tous | Pas encore en 3D : ombres, lumières ponctuelles/spot, particules et images placées dans l'espace (neige de 蓮之空 absente), modèles animés (squelette 3D), cartes de normales non vérifiées. | Une étape chacun. |
| 🟡 | Tous | Non confirmés contre le moteur : ordre des rotations (X puis Y puis Z), axe d'une lumière (−Z local), réglages du halo (`blend` = seuil, seuil − genou, 2 genou, 0,25/genou ; genou = seuil × feather), FOV vertical. Le halo augmente l'écart à l'aperçu de 蓮之空 (58 → 71). | Désassembler le calcul du halo et des lumières dans wallpaper64.exe ; `WALLORA_3D_DEBUG` / `WALLORA_EULER` / `WALLORA_LIGHT_AXIS` / `WALLORA_3D_ONLY` pour comparer. |
| 🟡 | 蓮之空 | Décor très sombre : ses scripts mettent `brightness` = `globalThis.stageBri` = 0,07 ; l'aperçu montre un décor plus clair (bords ~85 contre ~30). | Vérifier dans le moteur si `brightness` des modèles s'applique ainsi en HDR. |

## Scripts (2026-12-05 soir)
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟢 | Tous | Scripts lourds (étang des carpes 3816948983 : 28 ms par image dans QuickJS) : 20 i/s. | Moteur JavaScript = V8 (comme WE), crate `v8` 158 : 1,7 ms par image, 60 i/s sur niri. QuickJS reste en secours : `WALLORA_JS=quickjs`. Corpus 200 : 200 EXIT 0, mêmes erreurs de script, 2 fonds meilleurs, aucun pire. |
| 🟡 | Paquets | V8 vient précompilé (téléchargé par la crate `v8` à la compilation) : il faut le réseau au build, ou `RUSTY_V8_ARCHIVE` (Nix, AUR hors ligne). Chaque binaire qui lance des scripts embarque V8 : wallora-wayland / wallora-view / wallora-snapshot ≈ 85 Mo chacun (avant ~20). | Un seul binaire lecteur, ou V8 en bibliothèque partagée ; `strip` réduit aussi. Plateformes sans V8 précompilé : bascule auto vers QuickJS à prévoir. |
| 🟡 | Tous | `Intl` / `toLocale*` suivent la langue du système avec V8 (fr : 23:07:09, 05/12/2026) ; QuickJS répondait à l'américaine. | Conforme à WE (langue de Windows). |
| 🟢 | niri | Chaque arrêt de fond (changement de fond) plantait wallora-wayland (SIGSEGV dans le Vulkan de Mesa) : connexion Wayland fermée avant les surfaces GPU. | Réglé : surfaces détruites avant la boucle d'événements. 0 plantage sur 3 changements. |
| 🟡 | Tous | Maillages créés par script : `createModelData` / `createLayer` / `sortLayer` / `setParent` faits (carpes : écart à l'aperçu 85 → 8). Pas encore : maillages en perspective (`perspective: true`), plusieurs formes par calque testées sur un seul fond. | Chercher d'autres fonds à maillages de script dans le corpus. |

## Steam et Workshop (2026-12-05)
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🔴 | Paquets | `wallora-steam` (abonnements, collections) se lie à `libsteam_api.so`, bibliothèque propriétaire de Valve fournie par la crate `steamworks-sys`. Wallora est sous GPL-3.0 : à trancher avant toute distribution de binaires. | C'est un programme séparé, lancé par l'appli : on peut le livrer à part, ou ne pas le livrer (l'appli dit alors « l'outil Steam de Wallora est introuvable » et le reste marche). Décision de l'utilisateur. |
| 🟡 | Tous | Pendant chaque question posée à Steam (1 à 3 s), Steam affiche le compte « en jeu : Wallpaper Engine ». | Inévitable avec Steamworks ; les appels sont courts. |
| 🟡 | Tous | Connexion steamcmd : la connexion complète (mot de passe, Steam Guard, session gardée, puis téléchargement réel) n'a pas été jouée depuis l'appli. Vus : le formulaire, le refus d'envoyer un mot de passe vide, l'état « session gardée » et la déconnexion avec un faux fichier de session. On suppose que steamcmd range sa session sous la clé `ConnectCache` de `config.vdf` (c'est le cas du client Steam) : si ce n'est pas le cas, la page dira « steamcmd n'a pas gardé de session ». | À jouer une fois par l'utilisateur : Workshop → Compte Steam → Se connecter. |
| 🟡 | Tous | steamcmd absent : la page Compte Steam donne les commandes d'installation par distribution (Arch et dérivées, Ubuntu, Debian, Fedora, NixOS, Gentoo, archive de Valve), vérifiées le 2026-12-05 sur les index publics des distributions ; openSUSE non vérifié. Aucune n'a été exécutée sur une machine vierge. | Essayer chaque commande dans un conteneur de la distribution. |
| 🟡 | Paquets | La page « Parcourir le Workshop » télécharge les aperçus avec `ureq` + le TLS du système (`native-tls`, donc OpenSSL à la compilation et à l'exécution). | À inscrire dans les dépendances des paquets (AUR, Nix, AppImage). |
| 🟡 | Tous | Aperçus du Workshop gardés dans `~/.cache/wallora/workshop-previews` (~90 Ko par fond vu) : jamais vidé. | Limiter la taille ou l'âge du cache ; bouton « Vider » dans les Réglages. |
| 🟡 | Tous | Aperçus du Workshop : première image du GIF seulement (128 premiers Ko). Un GIF dont la première image dépasse 128 Ko reste sans aperçu (non rencontré sur 138 aperçus). | Reprendre la suite du fichier si la première image est incomplète. |
| 🟡 | Tous | Désabonnement d'un fond du dossier de Steam : Steam supprime ses fichiers ; si ce fond est en cours de lecture, comportement non testé. | À tester avec un fond du dossier Steam. |

## Textes (2026-12-05)
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟡 | Tous | Règle d'ancrage des textes changée pour tous (bord du texte sur l'origine, marge dehors, retour à la ligne `maxwidth`). Validée au pixel sur 麻匪 seulement. | Revérifier l'horloge de Tree Light et 2-3 fonds avec textes alignés à droite/en bas. |
| 🟡 | Tous | Son : échelle linéaire calée sur les scripts du corpus, pas lue dans WE. | Mesure réelle dans WE (Windows/Wine) un jour. |

## Lot 1 (2026-12-05)
| État | Où | Problème | Piste / solution |
|---|---|---|---|
| 🟡 | Tous | `alignment` des calques image appliqué (top, left, bottomleft…) : 12 fonds du corpus concernés. Validé sur Steam Summer 3000562427 seulement. | Revoir les 11 autres (dont 2169968659, 3047405322, 3577990983) à l'œil. |
| 🟡 | Tous | Couleur des calques passthrough/compose ignorée (les shaders de WE ne lisent pas g_Color). L'alpha reste appliqué alors que ces shaders ne le lisent pas non plus. | Trouver un fond avec un compose/fullscreen à alpha < 1. |
| 🟡 | 2067939514 Windows Visualizer | Aperçu = fond blanc, rendu = photo montagne (texture sauvegardée de l'effet blend, propriété `custombackground` vide). Le disque noir (util/black, même mécanisme) donne raison à notre rendu. | Vérifier dans WE réel. Traits noirs fins sur le rendu (barres audio au silence ?). |
| ✅ | 3141421197 GraspOfTheAbyss | Réparé au lot 3 (quads d'effets en pixels pour les passes à matrice) : spirale de chaînes rouge comme l'aperçu (planche lot 6). | Fait. |
| ✅ | 3830760058 蕾米埃尔 | Plus de rectangle (lots 1/3) ; le cadre photo est une option activée par défaut par l'auteur (planche lot 6). | Fait. |
