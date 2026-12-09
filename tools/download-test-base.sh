#!/usr/bin/env bash
# download-test-base.sh — downloads Wallora's test base (Wallpaper Engine Workshop wallpapers used to
# check the engine) with Valve's steamcmd, then shows it in the Wallora app ("Test base" menu).
#
#   tools/download-test-base.sh              guided install (asks before doing anything)
#   tools/download-test-base.sh --uninstall  removes the downloaded test base
#   tools/download-test-base.sh --help       this help (does nothing else)
#
# Options: --with-dev / --without-dev (developer's picks, asked otherwise), --yes (no questions
# except the Steam login), --throttle KBIT (download limit in kbit/s, 0 = none),
# --dir DIR (where to put it; default ~/.local/share/wallora/test-base).
#
# The Steam password and Steam Guard code are typed into steamcmd itself (Valve's tool); this script
# never sees them. steamcmd keeps its login in its own folder, never in the Steam client's.
set -u

APP=431960
LIST="$(cd "$(dirname "$0")" && pwd)/test-base.tsv"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}/wallora"
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/wallora/config.json"
DEST="$DATA/test-base"
STEAMCMD_DIR="$DATA/steamcmd"
STEAMCMD_HOME="$DATA/steamcmd-home"
STEAMCMD_URL="https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz"
# The SHA-256 of that archive, pinned: it is unpacked and then run, so a download that was
# tampered with must not become code that runs here. The digest below is the one of the
# archive Valve serves at the URL above, checked on 2026-12-09; the Arch package "steamcmd"
# pins the same digest for the same URL (aur.archlinux.org/cgit/aur.git/plain/PKGBUILD?h=steamcmd).
# Valve republishes the archive with every steamcmd release, so a new version needs a new
# digest here: the failure message explains how to compute it.
STEAMCMD_SHA256="cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c"

case "${LANG:-}${LC_ALL:-}" in *fr*) FR=1 ;; *) FR=0 ;; esac
t() { if [ "$FR" = 1 ]; then printf '%s\n' "$1"; else printf '%s\n' "$2"; fi; }
say() { printf '\n\033[1m%s\033[0m\n' "$(t "$1" "$2")"; }
fail() { printf '\n\033[31m%s\033[0m\n' "$(t "$1" "$2")" >&2; exit 1; }
ask() { # ask "fr" "en" default(o/n) -> 0 = yes
	local d=$3 r
	[ "$YES" = 1 ] && { [ "$d" = o ]; return; }
	if [ "$FR" = 1 ]; then printf '%s %s ' "$1" "$([ "$d" = o ] && echo '[O/n]' || echo '[o/N]')"; else printf '%s %s ' "$2" "$([ "$d" = o ] && echo '[Y/n]' || echo '[y/N]')"; fi
	read -r r </dev/tty || r=""
	r=${r:-$d}
	case "$r" in [oOyY]*) return 0 ;; *) return 1 ;; esac
}

sha256_of() { # sha256_of FILE -> the digest on stdout, nothing when no tool can do it
	local file=$1 out=""
	if command -v sha256sum >/dev/null; then out=$(sha256sum "$file" 2>/dev/null | cut -d' ' -f1)
	elif command -v shasum >/dev/null; then out=$(shasum -a 256 "$file" 2>/dev/null | cut -d' ' -f1)
	elif command -v openssl >/dev/null; then out=$(openssl dgst -sha256 "$file" 2>/dev/null | awk '{print $NF}')
	fi
	[ -n "$out" ] || return 1
	printf '%s\n' "$out"
}

UNINSTALL=0 YES=0 DEV="" THROTTLE=0
while [ $# -gt 0 ]; do
	case "$1" in
	--uninstall) UNINSTALL=1 ;;
	--yes | -y) YES=1 ;;
	--with-dev) DEV=1 ;;
	--without-dev) DEV=0 ;;
	--throttle) shift; THROTTLE=${1:-0} ;;
	--dir) shift; DEST=${1:?} ;;
	--help | -h) sed -n '2,/^set -u/p' "$0" | grep '^#' | sed 's/^# \{0,1\}//'; exit 0 ;;
	*) fail "Option inconnue : $1 (voir --help)" "Unknown option: $1 (see --help)" ;;
	esac
	shift
done
CONTENT="$DEST/steamapps/workshop/content/$APP"

# ---- config.json: the app finds the test base through the key "testlibrary" ----
set_config() { # set_config PATH | set_config "" (removes the key)
	if ! command -v python3 >/dev/null; then
		if [ -n "$1" ]; then t "Ajoute à la main dans $CONFIG : \"testlibrary\": \"$1\"" "Add by hand to $CONFIG: \"testlibrary\": \"$1\""
		else t "Retire à la main la ligne \"testlibrary\" de $CONFIG" "Remove the \"testlibrary\" line from $CONFIG by hand"; fi
		return
	fi
	python3 -I - "$CONFIG" "$1" <<'PY'
import json, os, sys
path, value = sys.argv[1], sys.argv[2]
try:
    with open(path) as f: c = json.load(f)
except (OSError, ValueError):
    c = {}
if value: c["testlibrary"] = value
else: c.pop("testlibrary", None)
os.makedirs(os.path.dirname(path), exist_ok=True)
tmp = path + ".tmp"
for _ in range(8):
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        break
    except FileExistsError:
        os.remove(tmp)          # a stale file, or a link: removed, never written through
else:
    raise SystemExit("cannot write " + tmp)
with os.fdopen(fd, "w") as f: json.dump(c, f, indent=2, ensure_ascii=False)
os.replace(tmp, path)
PY
}

# ---- uninstall ----
if [ "$UNINSTALL" = 1 ]; then
	[ -d "$DEST" ] || fail "Pas de base de test dans $DEST." "No test base in $DEST."
	size=$(du -sh "$DEST" 2>/dev/null | cut -f1)
	say "Désinstallation de la base de test" "Uninstalling the test base"
	t "Dossier : $DEST ($size)" "Folder: $DEST ($size)"
	ask "Le supprimer ?" "Delete it?" n || exit 0
	rm -rf -- "$DEST" && set_config ""
	t "Supprimé. steamcmd reste dans $STEAMCMD_DIR (et sa connexion dans $STEAMCMD_HOME) : supprime ces dossiers si tu n'en veux plus." \
	  "Deleted. steamcmd stays in $STEAMCMD_DIR (its login in $STEAMCMD_HOME): delete those folders if you no longer want them."
	exit 0
fi

{ : </dev/tty; } 2>/dev/null || fail "Lance ce script dans un terminal (il pose des questions et steamcmd demande le mot de passe)." \
	"Run this script in a terminal (it asks questions and steamcmd asks for the password)."
[ -f "$LIST" ] || fail "Liste introuvable : $LIST" "List not found: $LIST"

say "Wallora — base de test" "Wallora — test base"
count() { awk -F'\t' -v g="$1" '$2==g' "$LIST" | wc -l; }
base_n=$(count base); dev_n=$(count dev)
mb() { awk -F'\t' -v g="$1" '$2==g {s+=$3} END {printf "%.1f", s/1000}' "$LIST"; }
t "Des fonds du Workshop de Wallpaper Engine pour tester Wallora : $base_n fonds de base ($(mb base) Go)," \
  "Wallpaper Engine Workshop wallpapers to test Wallora: $base_n base wallpapers ($(mb base) GB),"
t "plus, si tu veux, la sélection du développeur : $dev_n fonds ($(mb dev) Go). Tous classés « Everyone » (pas de NSFW)." \
  "plus, if you want, the developer's picks: $dev_n wallpapers ($(mb dev) GB). All rated \"Everyone\" (no NSFW)."
t "Ils iront dans : $DEST" "They go to: $DEST"

say "Ce qu'il faut" "What you need"
t "1. Un compte Steam qui possède la licence Wallpaper Engine (Steam l'exige pour le Workshop ; sans compte, refusé : vérifié)." \
  "1. A Steam account that owns a Wallpaper Engine licence (Steam requires it for the Workshop; anonymous is refused: checked)."
t "   Pas besoin de l'installer ni de le lancer : si ses fichiers communs manquent, ce script les récupère aussi par steamcmd." \
  "   No need to install or run it: if its shared files are missing, this script fetches them through steamcmd too."
t "2. steamcmd, l'outil de téléchargement officiel de Valve (installé ci-dessous si absent)." \
  "2. steamcmd, Valve's official download tool (installed below if missing)."
t "3. curl ou wget, et tar (presque toujours déjà là)." "3. curl or wget, and tar (almost always there already)."
found_assets=0
for a in "${WALLORA_ASSETS:-}" "$DATA/assets" "$HOME/.local/share/Steam/steamapps/common/wallpaper_engine/assets" "$HOME/.steam/steam/steamapps/common/wallpaper_engine/assets"; do
	[ -n "$a" ] && [ -d "$a/shaders" ] && { found_assets=1; break; }
done
[ "$found_assets" = 1 ] || t "Fichiers communs de Wallpaper Engine absents de ce PC : ils seront téléchargés après la connexion (~1 Go)." \
	"Wallpaper Engine's shared files are not on this PC: they will be downloaded after the login (~1 GB)."
ask "On continue ?" "Continue?" o || exit 0

# ---- steamcmd ----
STEAMCMD=""
for c in "${WALLORA_STEAMCMD:-}" "$STEAMCMD_DIR/steamcmd.sh" "$(command -v steamcmd 2>/dev/null)" /usr/games/steamcmd; do
	[ -n "$c" ] && [ -x "$c" ] && { STEAMCMD=$c; break; }
done
if [ -z "$STEAMCMD" ]; then
	say "steamcmd n'est pas installé" "steamcmd is not installed"
	t "Je peux télécharger la version officielle de Valve dans $STEAMCMD_DIR (~3 Mo, puis il se met à jour seul, ~60 Mo)." \
	  "I can download Valve's official build into $STEAMCMD_DIR (~3 MB, then it updates itself, ~60 MB)."
	t "Ou installe-le avec ta distribution (Arch : AUR « steamcmd » ; Debian/Ubuntu : « steamcmd » dans non-free/multiverse), puis relance ce script." \
	  "Or install it from your distribution (Arch: AUR \"steamcmd\"; Debian/Ubuntu: \"steamcmd\" in non-free/multiverse), then run this script again."
	ask "Télécharger steamcmd maintenant ?" "Download steamcmd now?" o || exit 0
	mkdir -p "$STEAMCMD_DIR" || exit 1
	archive="$STEAMCMD_DIR/steamcmd_linux.tar.gz"
	if command -v curl >/dev/null; then curl -fsSL -o "$archive" "$STEAMCMD_URL"; elif command -v wget >/dev/null; then wget -q -O "$archive" "$STEAMCMD_URL"; else fail "Ni curl ni wget : installe l'un des deux." "Neither curl nor wget: install one of them."; fi \
		|| fail "Téléchargement de steamcmd raté." "steamcmd download failed."
	# The archive is unpacked and then run, so its digest is checked before any of it is used:
	# a download that was tampered with must not become code that runs here.
	digest=$(sha256_of "$archive") || fail "Aucun outil SHA-256 (sha256sum, shasum ou openssl) : installe l'un des trois." "No SHA-256 tool (sha256sum, shasum or openssl): install one of them."
	if [ "$digest" != "$STEAMCMD_SHA256" ]; then
		t "L'archive steamcmd téléchargée ne correspond pas à l'empreinte attendue." "The downloaded steamcmd archive does not match the expected digest."
		t "Attendu : $STEAMCMD_SHA256" "Expected: $STEAMCMD_SHA256"
		t "Obtenu  : $digest" "Got     : $digest"
		t "Fichier : $archive" "File    : $archive"
		fail "Valve change cette archive à chaque version de steamcmd : pour mettre à jour l'empreinte, calcule-la sur le fichier téléchargé (sha256sum) et remplace STEAMCMD_SHA256 dans tools/download-test-base.sh." \
			"Valve changes this archive with every steamcmd release: to update the digest, compute it on the downloaded file (sha256sum) and replace STEAMCMD_SHA256 in tools/download-test-base.sh."
	fi
	tar -xzf "$archive" -C "$STEAMCMD_DIR" || fail "Extraction de steamcmd ratée." "steamcmd extraction failed."
	rm -f "$archive"
	STEAMCMD="$STEAMCMD_DIR/steamcmd.sh"
fi
mkdir -p "$STEAMCMD_HOME" "$DEST"
# Its own HOME: steamcmd would otherwise write into the Steam client's files (login, library list).
scmd() { HOME="$STEAMCMD_HOME" "$STEAMCMD" "$@"; }

say "Vérification de steamcmd (la première fois il se met à jour, ~1 min)…" "Checking steamcmd (the first time it updates itself, ~1 min)…"
if ! scmd +quit >/dev/null 2>&1; then
	t "steamcmd ne démarre pas. Il lui faut souvent les bibliothèques 32 bits :" "steamcmd does not start. It often needs 32-bit libraries:"
	t "  Arch / EndeavourOS / CachyOS : sudo pacman -S lib32-gcc-libs   (dépôt multilib activé)" "  Arch / EndeavourOS / CachyOS: sudo pacman -S lib32-gcc-libs   (multilib repository enabled)"
	t "  Debian / Ubuntu : sudo dpkg --add-architecture i386 && sudo apt update && sudo apt install lib32gcc-s1" "  Debian / Ubuntu: sudo dpkg --add-architecture i386 && sudo apt update && sudo apt install lib32gcc-s1"
	t "  Fedora : sudo dnf install glibc.i686 libstdc++.i686" "  Fedora: sudo dnf install glibc.i686 libstdc++.i686"
	fail "Installe-les puis relance ce script." "Install them, then run this script again."
fi

# ---- Steam login ----
say "Connexion à Steam" "Steam login"
t "Ton mot de passe et ton code Steam Guard se tapent dans steamcmd (l'outil de Valve) ; ce script ne les voit jamais." \
  "Your password and Steam Guard code are typed into steamcmd (Valve's tool); this script never sees them."
t "La connexion est gardée dans $STEAMCMD_HOME : les fois suivantes, seul le nom de compte est demandé." \
  "The login is kept in $STEAMCMD_HOME: next time, only the account name is asked."
ACCOUNT="${WALLORA_STEAM_ACCOUNT:-}"
while [ -z "$ACCOUNT" ]; do
	printf '%s ' "$(t 'Nom de compte Steam :' 'Steam account name:')"
	read -r ACCOUNT </dev/tty || exit 1
done
# The name goes on steamcmd's command line, where a token that starts with a sign is read as a
# command and one that starts with @ as an option: the same rule the application applies.
bad_account=0
case "$ACCOUNT" in ''|+*|-*|@*|*+*|*[[:space:]]*) bad_account=1 ;; esac
[ "${#ACCOUNT}" -le 64 ] || bad_account=1
[ "$bad_account" = 0 ] || fail "Le nom de compte n'est pas un nom de compte Steam : ni espace, ni signe +, et il ne commence ni par +, ni par -, ni par @." \
	"The account name is not a Steam account name: no space, no + sign, and it does not start with +, - or @."
logged_in() { scmd +login "$ACCOUNT" +quit </dev/null 2>&1 | grep -q -E 'Steam Public\.\.\.OK|Logged in OK'; }
if ! logged_in; then
	t "steamcmd va demander le mot de passe, puis le code Steam Guard (appli Steam ou e-mail)." \
	  "steamcmd will ask for the password, then the Steam Guard code (Steam app or e-mail)."
	scmd +login "$ACCOUNT" +quit </dev/tty
fi
logged_in || fail "La connexion n'a pas abouti. Relance le script et vérifie le compte, le mot de passe et le code Steam Guard." \
	        "The login did not succeed. Run the script again and check the account, password and Steam Guard code."
t "Connecté ✓" "Logged in ✓"

# ---- Wallpaper Engine's shared files (shaders, materials) for scene wallpapers ----
# The Windows build's files, through the account's licence; Wallpaper Engine itself never runs.
if [ "$found_assets" = 0 ]; then
	say "Fichiers communs de Wallpaper Engine (~1 Go)" "Wallpaper Engine's shared files (~1 GB)"
	if ask "Les télécharger maintenant ? (sans eux, seuls les fonds vidéo s'affichent)" "Download them now? (without them only video wallpapers show)" o; then
		WE="$DATA/wallpaper_engine"
		scmd +@sSteamCmdForcePlatformType windows +force_install_dir "$WE" +login "$ACCOUNT" +app_update "$APP" validate +quit 2>&1 \
			| sed -u 's/\x1b\[[0-9;]*m//g' | grep --line-buffered -o -E "Success! App '$APP'[^.]*|ERROR![^.]*|Update state[^,]*, progress: [0-9.]+" | uniq
		if [ -d "$WE/assets/shaders" ]; then
			[ -e "$DATA/assets" ] || ln -s "$WE/assets" "$DATA/assets"
			t "Fichiers communs installés ✓ ($WE)" "Shared files installed ✓ ($WE)"
		else
			t "⚠ Échec : ce compte n'a sans doute pas la licence Wallpaper Engine. Les fonds « scène » resteront noirs." \
			  "⚠ Failed: this account probably has no Wallpaper Engine licence. Scene wallpapers will stay black."
		fi
	fi
fi

# ---- what to download ----
if [ -z "$DEV" ]; then
	if ask "Ajouter aussi la sélection du développeur ($dev_n fonds, $(mb dev) Go) ?" "Also add the developer's picks ($dev_n wallpapers, $(mb dev) GB)?" o; then DEV=1; else DEV=0; fi
fi
groups="base"; [ "$DEV" = 1 ] && groups="base dev"
mapfile -t TODO < <(awk -F'\t' -v g=" $groups " '!/^#/ && index(g, " " $2 " ") {print $1 "\t" $4}' "$LIST" | head -n "${WALLORA_TEST_LIMIT:-100000}")
WANT=()
declare -A TITLE
for row in "${TODO[@]}"; do
	id=${row%%$'\t'*}; TITLE[$id]=${row#*$'\t'}
	[ -f "$CONTENT/$id/project.json" ] || WANT+=("$id")
done
total=${#TODO[@]}; left=${#WANT[@]}
t "$((total - left)) / $total déjà là, $left à télécharger." "$((total - left)) / $total already there, $left to download."

# ---- download (two passes: big items sometimes time out the first time) ----
download() {
	local args=() id n=0
	for id in "$@"; do args+=(+workshop_download_item "$APP" "$id"); done
	scmd +force_install_dir "$DEST" +login "$ACCOUNT" +set_download_throttle "$THROTTLE" "${args[@]}" +quit 2>&1 \
		| sed -u 's/\x1b\[[0-9;]*m//g' | grep --line-buffered -o -E 'Success\. Downloaded item [0-9]+|ERROR! Download item [0-9]+ failed[^.]*' \
		| while read -r line; do
			id=$(grep -o -E '[0-9]{6,}' <<<"$line" | head -1); n=$((n + 1))
			case "$line" in Success*) printf '  [%d/%d] ✓ %s\n' "$n" "$#" "${TITLE[$id]:-$id}" ;; *) printf '  [%d/%d] ✗ %s (%s)\n' "$n" "$#" "${TITLE[$id]:-$id}" "$(t 'réessai plus tard' 'retried later')" ;; esac
		done
}
if [ "$left" -gt 0 ]; then
	say "Téléchargement (Ctrl+C pour arrêter ; relancer reprend où ça s'est arrêté)" "Downloading (Ctrl+C to stop; running again resumes)"
	download "${WANT[@]}"
	AGAIN=()
	for id in "${WANT[@]}"; do [ -f "$CONTENT/$id/project.json" ] || AGAIN+=("$id"); done
	if [ ${#AGAIN[@]} -gt 0 ]; then
		say "Nouvel essai pour ${#AGAIN[@]} fond(s)…" "Retrying ${#AGAIN[@]} wallpaper(s)…"
		download "${AGAIN[@]}"
	fi
fi

# ---- done ----
have=0 missing=()
for row in "${TODO[@]}"; do id=${row%%$'\t'*}; if [ -f "$CONTENT/$id/project.json" ]; then have=$((have + 1)); else missing+=("$id"); fi; done
set_config "$CONTENT"
say "Fini : $have / $total fonds." "Done: $have / $total wallpapers."
[ ${#missing[@]} -gt 0 ] && t "Manquants (retirés du Workshop ou erreur réseau ; relance le script pour réessayer) : ${missing[*]}" \
	"Missing (removed from the Workshop or a network error; run the script again to retry): ${missing[*]}"
t "Dans Wallora : en haut de la bibliothèque, choisis « Base de test » (relance l'appli si elle était ouverte)." \
  "In Wallora: at the top of the library, choose \"Test base\" (restart the app if it was open)."
t "Pour tout enlever : $0 --uninstall" "To remove it all: $0 --uninstall"
