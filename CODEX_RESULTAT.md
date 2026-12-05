# Résultat du diagnostic Wallora

Branche locale `codex/diagnostic` dans `~/Documents/wallora-codex`. Référence du rendu `dc7ab25`. Les preuves de rendu sont sous `target/diagnostic/` dans le clone.

## Livré

| Partie | Résultat |
| --- | --- |
| A1 | Schéma JSON 1 et export texte, données machine/moteur, versions de formats, géométrie des calques et recadrage partagé avec le rendu. |
| A2 | Même assainisseur pour les deux exports. Test avec faux dossier personnel, login, nom de machine, IP, MAC et comptes Steam. Écriture locale en mode `0600` vérifiée sous écritures concurrentes. |
| A3 | `wallora-report`, `wallora-snapshot --report`, enregistrement dans les deux lecteurs après la première présentation, au plus une fois par minute en lecture et à l’arrêt propre. |
| A4 | Compilation, tests, Clippy, comparaison des 200 fonds, génération des 217 rapports et mesures de trois ancres. |
| A5 | Documentation anglaise et française dans `docs/diagnostic-report.md` et `docs/diagnostic-report.fr.md`. |
| B1 | Caméra et zoom à clés, copie d’effet dans le tampon d’historique sur GPU et lecture des masques `MDLV0023`. |
| B2 | Alignement des images, RGB des calques passthrough et compose vérifié sur GPU. |
| B3 | Heuristique `uses_mvp` vérifiée à partir de `passthrough.vert` installé, avec branche inactive et active, commentaire et inclusion préparés en mémoire. |

## Validations

- `cargo build --offline --release -j 24` terminé avec le commit `008307c3811b35bcea520ea0c093d346ab0bb484`.
- `cargo test --offline --release --workspace -j 24` a passé **54 tests**, avec zéro échec. Les tests GPU et le test sur le shader installé ont été exécutés.
- `cargo clippy --offline --release --workspace --all-targets -j 24 -- -D warnings` a terminé avec **zéro avertissement**.
- Exports JSON sur la sortie standard et texte vers un fichier vérifiés avec `wallora-report`. Le bureau GNOME, la session Wayland et les deux écrans figurent dans les rapports. Les mesures GPU ont utilisé la Radeon RX 9060 XT sous Vulkan.

| Lot | Exécutés et JSON valides | Mesure GPU | Avec shaders refusés | Avec erreurs de scripts | Avec objets ignorés | Avec passes sautées |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Corpus | 200/200 | 200/200 | 0 | 6 | 71 | 0 |
| Échantillons | 17/17 | 17/17 | 0 | 0 | 7 | 0 |

- **200 `EXIT 0` avant et 200 après**. Image à 640 px, temps de scène à 3 s. Pire hausse de l’écart à l’aperçu **+0,3** pour `3834803915`, de 76,5 à 76,8, sous le seuil de +3. **142/200** paires ont des pixels RGB identiques.
- L’horloge murale des processus des quatre fonds sensibles à la date était fixée à **2026-12-05 16:00:00 UTC** des deux côtés. L’horloge système et les temporisations monotones étaient indépendantes. Les écarts avant et après étaient `1888636115` 37,5/37,5, `2911866381` 44,8/44,8, `3835292775` 68,4/68,4, `3096582889` 23,2/23,2.
- Les relevés complets se trouvent dans `target/diagnostic/before/bilan.tsv`, `after/bilan.tsv` et `samples/bilan.tsv`. Le protocole de `tri/snapshots.sh` a été repris dans `target/diagnostic/corpus.py` pour contrôler aussi l’export JSON et l’horloge des processus.

### Ancres

Pour chaque paire, le PNG à 640 px et à 3 s a été rendu avec les mêmes entrées. Le second rendu masque un seul objet via `WALLORA_HIDE`. Un pixel est compté si l’écart d’un canal RGB dépasse 8. Les boîtes sont indiquées en `(gauche, haut, droite, bas)`. La comparaison accepte un pixel de tolérance après l’arrondi de la géométrie.

| Fond et objet | Boîte annoncée | Boîte mesurée | Pixels modifiés hors tolérance |
| --- | --- | --- | ---: |
| `3000562427`, objet `9126` | (242,05 / 62,86 / 384,0 / 72,68) | (242 / 63 / 384 / 73) | 0 |
| `2370927443`, objet `3074` | (19,12 / 258,96 / 203,77 / 292,08) | (33 / 273 / 186 / 278) | 0 |
| `3830760058`, objet `34` | (21,94 / 17,88 / 621,73 / 347,58) | (22 / 18 / 622 / 348) | 0 |

L’essai exploratoire sur le calque `729` du fond `3000562427` a aussi modifié 454 pixels au-delà du rectangle du calque dans l’image composée. Le témoin à deux rendus identiques ne présentait aucun écart. Le calque supérieur `9126` du même fond a fourni la comparaison directe. Un test Vulkan distinct a vérifié le recadrage d’une scène 40 × 20 vers une sortie 20 × 20 en comparant chaque pixel à la boîte calculée. Les preuves sont dans `target/diagnostic/anchors/`.

## Limites de validation

Les deux lecteurs de bureau ont été compilés. Leur démarrage réel, la cadence des écritures après une minute, l’écriture sur SIGTERM et l’affichage multi-écran en direct restent à observer dans une session de test. La géométrie publiée décrit les sommets fournis au rendu. La transparence, certains shaders et les effets peuvent modifier l’empreinte visible. Les noms Steam connus localement ou explicitement libellés sont masqués. Un texte personnalisé peut contenir un alias que la machine ne connaît pas. Les propriétés enregistrées restent à relire avant partage.

## Commits d’implémentation

Sortie de `git log --oneline main..codex/diagnostic` avant l’enregistrement de ce rapport.

```text
008307c Cover camera, composition, copy, masks and shader regressions
fbd8412 Export private diagnostic reports from offscreen and live playback
c2b66cb Expose renderer diagnostics and presentation geometry
```

## Fichiers hors `crates/wallora-report`

| Chemin | Rôle |
| --- | --- |
| `Cargo.lock` | Dépendances locales du rapport et des lecteurs. |
| `crates/wallora-desktop/Cargo.toml`, `crates/wallora-desktop/src/lib.rs`, `crates/wallora-desktop/src/session.rs`, `crates/wallora-desktop/src/gnome.rs` | Détection locale du bureau et données de sortie GNOME. |
| `crates/wallora-render/src/lib.rs`, `crates/wallora-render/src/assets.rs`, `crates/wallora-render/src/layers.rs`, `crates/wallora-render/src/diagnostics.rs`, `crates/wallora-render/src/gpu.rs`, `crates/wallora-render/src/timing.rs` | Provenance des ressources, géométrie et mesures du moteur, tests d’ancrage, de copie et de composition. |
| `crates/wallora-render/src/bin/wallora-snapshot.rs` | Point d’entrée déplacé dans le crate du rapport. Le nom du binaire et les options de capture sont conservés. |
| `crates/wallora-render/src/material.rs`, `crates/wallora-formats/src/mdl.rs` | Tests de l’heuristique shader et des masques. |
| `crates/wallora-view/Cargo.toml`, `crates/wallora-view/src/main.rs`, `crates/wallora-wayland/Cargo.toml`, `crates/wallora-wayland/src/main.rs` | Enregistrement et clôture du rapport en lecture réelle. |
| `docs/diagnostic-report.md`, `docs/diagnostic-report.fr.md` | Documentation et exemple de chaque commande. |
| `CODEX_RESULTAT.md` | Rapport de mission. |
