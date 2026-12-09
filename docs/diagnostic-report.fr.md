# Rapports de diagnostic Wallora

[English](diagnostic-report.md)

Le rapport indique comment Wallora a chargé un fond et où le moteur a placé ses calques. Il reste sur la machine. Relisez le rapport avant d'en joindre une copie à un signalement.

## Créer et retrouver un rapport

Dans l'appli, choisissez un fond puis **Signaler un problème** dans le panneau de détails. La page affiche tout le rapport en texte avant que quoi que ce soit ne quitte la machine. **Copier le rapport** le met dans le presse-papiers ; **Copier le nom et le numéro** ne copie que le titre et le numéro Workshop. La page prend le rapport de la dernière lecture s'il existe. Sinon elle en calcule un hors écran, sans vos écrans : appliquez le fond une minute puis rouvrez la page pour le rapport complet.

Les lecteurs GNOME, X11 et layer-shell enregistrent le rapport après la première image présentée. Ils l'actualisent au plus une fois par minute pendant la lecture, puis à l'arrêt propre, y compris sur SIGINT et SIGTERM. Un arrêt forcé peut laisser la dernière mise à jour terminée dans le cache.

Le chemin est `$XDG_CACHE_HOME/wallora/reports/<id>.json`. Par défaut, il s'agit de `~/.cache/wallora/reports/<id>.json`. Le nom du dossier identifie le rapport du fond. Chaque écriture réussie remplace le fichier précédent de manière atomique. Seul le propriétaire du nouveau fichier peut le lire et le modifier.

`wallora-report` produit le rapport hors écran, sans PNG ni fenêtre. Sans `--out`, la commande écrit sur la sortie standard. Ajoutez `--text` pour le format texte. La commande utilise la détection des ressources de Wallora et les valeurs enregistrées pour le fond sélectionné.

```sh
wallora-report /chemin/du/fond --out rapport.json
wallora-report /chemin/du/fond --text --out rapport.txt
```

`--from` lit un rapport enregistré à la place d'un fond, le repasse dans l'assainisseur et l'affiche, par exemple en texte :

```sh
wallora-report --from ~/.cache/wallora/reports/<id>.json --text
```

Ajoutez `--report` à la commande de capture hors écran pour documenter la géométrie exacte de l'image. Le workspace compile les deux commandes. Vous pouvez aussi les compiler avec `cargo build --release -p wallora-report`.

```sh
wallora-snapshot /chemin/du/fond sortie.png --assets ~/.local/share/wallora/assets --width 640 --time 3 --report rapport.json
```

## Schéma 1

| Section | Contenu |
| --- | --- |
| `machine` | Distribution (`NAME`, `VERSION_ID`, `ID`), noyau, bureau et protocole d'affichage, modèle et cœurs CPU, mémoire en Kio, GPU choisi et pilote, backend et version de l'API Vulkan, dimensions, échelles, fréquences et orientations des écrans. |
| `wallora` | Version du paquet, commit Git à la compilation s'il est disponible, lecteur et valeurs enregistrées pour `preset`, `fps`, `playbackmaximized`, `playbackfullscreen`, `playbackfocus`, `playbackonbattery`, `gamescreen` et les réglages d'affichage de la bibliothèque. |
| `wallpaper` | Identifiant numérique Workshop s'il est disponible, titre, type, classification, versions de l'archive, de la scène, des textures et des modèles rencontrées, nombres d'objets et propriétés modifiées enregistrées. |
| `anchors` | Dimensions de la scène, projections déclarée et appliquée, dimensions et recadrage des sorties, visibilité, origine, échelle, angles, taille, alignement, profondeur de parallaxe, fusion, effets et rectangles par objet. |
| `engine` | Shaders refusés, ressources indisponibles, erreurs de scripts dédoublonnées, objets ignorés, passes d'effets sautées et statistiques de rendu. |

Une valeur indisponible est `null`. L'export texte reprend les valeurs assainies et les champs du JSON.

### Rectangles et temps de rendu

Les coordonnées commencent en haut à gauche de chaque sortie. `rect_px` donne `[x, y, largeur, hauteur]` après projection. `clipped_rect_px` donne la partie comprise dans la sortie. Les rectangles de chaque objet suivent l'ordre de `anchors.outputs`. `machine.screens` décrit les écrans de la session. Une capture a une sortie, celle du PNG. En lecture, l'échantillon décrit les surfaces présentées pendant l'image mesurée. La géométrie masquée, non prise en charge ou vide peut avoir un rectangle nul.

Le moteur calcule ces limites à partir des quads et sommets de particules transmis au GPU, avec le même recadrage que celui du blit. La transparence, les déplacements de sommets par les shaders et les effets qui étendent les pixels peuvent modifier l'empreinte visible. Wallora indique une perspective déclarée lorsqu'elle est présente. Son moteur dessine actuellement ses scènes en projection orthographique.

Le temps CPU couvre la préparation de l'image et la soumission des commandes. Le temps GPU additionne les commandes de rendu de scène horodatées. L'échantillonnage reste asynchrone en lecture. La moyenne GPU reste vide lorsque l'échantillon est indisponible ou incomplet. Les mesures en lecture couvrent la dernière période du rapport. Hors écran, le rapport mesure une image et laisse le débit vide. Les erreurs de script gardent jusqu'à 160 caractères après assainissement et affichent leur nombre d'occurrences. Au-delà de 512 erreurs distinctes, les occurrences supplémentaires sont comptées séparément.

## Données incluses et vie privée

Le rapport exclut la configuration des comptes, les détails des interfaces réseau, les variables d'environnement brutes et les autres fonds. L'assainisseur masque les noms de connexion et de machine, les adresses IP et MAC reconnues, les identifiants Steam et les noms de compte connus localement ou signalés comme tels. La liste locale des comptes Steam sert uniquement à repérer les noms à masquer.

Les chemins personnels utilisent `~`. Les segments égaux au nom de connexion utilisent `<user>`. Les autres chemins absolus sont masqués. Les noms de fonds et de calques et certaines propriétés personnalisées proviennent des auteurs ou de l'utilisateur. Relisez ces champs avant tout partage s'ils contiennent du texte personnel.
