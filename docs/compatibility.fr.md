# Liste de compatibilité

[English](compatibility.md)

[`compatibility.tsv`](compatibility.tsv) dit quels fonds du Workshop Wallora lit, et à quel point
ils sont fidèles. Une ligne par fond, colonnes séparées par des tabulations :

| Colonne | Sens |
| --- | --- |
| Workshop id | Le numéro dans l'adresse du fond sur le Workshop. |
| Title | Le titre du fond sur le Workshop. |
| Type | `scene`, `video` ou `web`. |
| Status | `good` : comme dans Wallpaper Engine. `issues` : se lit, avec des différences visibles (les décrire dans la note). `renders` : dessiné sans erreur par la vérification automatique, pas encore regardé. `fails` : ne se lit pas. |
| Preview difference | Score automatique par rapport à l'aperçu du fond, plus bas = plus proche. Les fonds animés et les aperçus pris à un autre moment ont un score élevé même quand ils sont justes : c'est un indice, pas une note. |
| Checked | Date de la vérification (AAAA-MM-JJ). |
| Source | `auto` (vérification par captures de Wallora) ou `report` (quelqu'un l'a regardé). |
| Note | Ce qui diffère, le bureau, la carte graphique. |

Les premières lignes sont la base de test de Wallora (`tools/test-base.tsv`), vérifiée
automatiquement le 2026-12-11 : les 199 scènes sont dessinées sans erreur. Les lignes vérifiées
le 2026-12-16 viennent de `tools/preview-check.sh`, qui dessine chaque fond et compare son aperçu
au dessin et à chaque image de son paquet, à plusieurs recadrages. Leur note dit quand l'aperçu
n'est pas du tout dans le paquet (une composition, un autre moment d'une animation) : le score ne
dit alors rien du dessin. Pour une vidéo, le score compare le dessin à l'image de la vidéo au même
moment, car son aperçu en montre souvent un autre moment.

```
tools/preview-check.sh --assets CHEMIN_DES_ASSETS_DE_WALLPAPER_ENGINE DOSSIER_DU_FOND... > out.tsv
```

## Ajouter ou corriger une ligne

Propose une pull request qui modifie la ligne du fond, ou en ajoute une, en gardant les lignes
triées par numéro Workshop. Le signalement de quelqu'un qui a regardé le fond remplace une ligne
`auto` : mets la source à `report` et décris ce que tu as vu dans la note. Seuls les fonds classés
« Everyone » sur le Workshop entrent dans cette liste.
