# Feuille de route de Wallora

[English](ROADMAP.md)

Ce que Wallora vise, par étapes. Rien n'est promis à une date : l'ordre peut changer selon vos
signalements. Wallora reste gratuit et sans serveur à lui : le Workshop passe par votre client
Steam, et tout ce qui est partagé vit sur GitHub.

## Bientôt (0.13a – 0.15a)

**Réalisé** — Rotation par collection et par écran, pause et historique dans les deux sens.

- Les raccourcis affichent une notification brève avec le résultat de l’action.
- Sous X11, règle les touches dans Raccourcis. Elles fonctionnent fenêtre fermée sans modifier la configuration du gestionnaire de fenêtres.
- Un bandeau ouvre les réglages pour installer ou mettre à jour l’extension GNOME et restaurer la version précédente.
- GNOME met par défaut le fond en pause quand la fenêtre agrandie au premier plan couvre l’écran.
- Le mode présentable garde un fond par écran et reprend chaque minuterie après une bascule globale ou individuelle.
- Le filtre d’orientation local combine la recherche avec les dimensions des scènes, vidéos ou aperçus mises en cache.
- Chaque écran propose Remplir, Ajuster avec bandes floutées ou colorées, Étirer et Centrer.
- Le lecteur et la rotation démarrent aussi sans gestionnaire systemd utilisateur.
- Une plage horaire locale ou l’application au premier plan choisit entre deux fonds par écran.
- Les profils Travail, Jeu et Nuit changent les fonds et les réglages de lecture avec un raccourci.

## Ensuite (0.2 – 0.3)

- Les fonds Web locaux affichent HTML, CSS et JavaScript en 1280 × 720 sur un écran virtuel privé. Les ressources doivent être locales. Réseau, son et appels spécifiques à Wallpaper Engine restent indisponibles. Prérequis indispensables pour ces fonds uniquement : Bubblewrap, xvfb-run, Xauth, Python 3 avec PyGObject et Cairo, GTK 3 et WebKitGTK 4.1.
- Les matériaux 3D à base tangente standard acceptent les cartes de normales RG88 et alpha/vert.
- Les anciens modèles articulés MDLV0013 lisent désormais les pistes du squelette. Les événements associés restent ignorés.

## Vers la 1.0

1. **Paquets** : AUR, Flatpak, AppImage signée.
2. **Plus de bureaux en natif** : KDE et Hyprland.
3. **Liste de compatibilité partagée** : quels fonds marchent, tenue dans le dépôt GitHub et
   enrichie par vos signalements.
4. **Traductions** : faites par IA, améliorées par vous. Une correction se propose sur GitHub.

## Participer

Le plus utile : signaler un fond qui s'affiche mal (voir le [README](README.fr.md)). Les
corrections de traduction et de la liste de compatibilité sont bienvenues en pull request.
