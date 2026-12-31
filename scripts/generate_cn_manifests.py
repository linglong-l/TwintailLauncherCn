#!/usr/bin/env python3
"""Generate the bundled China (CN) game manifests from official APIs.

The output directory contains `repository.json` plus one manifest per available
China game. Game data is taken from the official China launcher APIs
(combo/basic/games endpoints and the CN chunk downloader build/patch APIs), and
the baseline `extra` tweak options come from the upstream
`TwintailTeam/game-manifests` repository on GitHub. No version, URL, checksum,
size, or display name is fabricated.

Network requests are attempted first. Raw responses are cached in `--cache-dir`
(default `.cache/cn`) and used as a fallback when a request cannot reach the
network. When neither network nor cache is available, the existing bundled
output (`game-manifests-cn/`) is preserved so China support remains available.

Usage:
    python3 scripts/generate_cn_manifests.py --output game-manifests-cn
    python3 scripts/generate_cn_manifests.py --cache-dir .cache/cn --output game-manifests-cn
    python3 scripts/generate_cn_manifests.py --global-manifests-base-url \\
        https://raw.githubusercontent.com/TwintailTeam/game-manifests/main
"""

from __future__ import annotations

import argparse
import json
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

COMBO_URL = (
    "https://hyp-api.mihoyo.com/hyp/hyp-connect/api/getGameComboInfo"
    "?channel=0&launcher_id=jGHBHlcOq1&sub_channel=0"
)
BASIC_URL = (
    "https://hyp-api.mihoyo.com/hyp/hyp-connect/api/getAllGameBasicInfo"
    "?launcher_id=jGHBHlcOq1&language=zh-cn&game_id="
)
GAMES_URL = (
    "https://hyp-api.mihoyo.com/hyp/hyp-connect/api/getGames"
    "?launcher_id=jGHBHlcOq1&language=zh-cn"
)
DOWNLOADER_API = "https://api-takumi.mihoyo.com/downloader/sophon_chunk/api"
DEFAULT_GLOBAL_MANIFESTS_BASE_URL = (
    "https://raw.githubusercontent.com/TwintailTeam/game-manifests/main"
)

# Raw display names for the CN manifests. These are the launcher-facing names
# used by the fork; per-locale display names come from the locale files.
DISPLAY_NAMES = {
    "hyg_cn": "PetitPlanet (China)",
    "nap_cn": "ZenlessZoneZero (China)",
    "hkrpg_cn": "Honkai: StarRail (China)",
    "hk4e_cn": "YuanShen (China)",
    "bh3_cn": "HonkaiImpact 3rd (China)",
}

# `screenshot_dir` is resolved relative to the data directory for Star Rail on
# the CN launcher and relative to the game directory for the others.
SCREENSHOT_RELATIVE_TO = {
    "hkrpg_cn": "data_dir",
}

# Global manifests provide the baseline extra options for each game family.
GLOBAL_EXTRA_FILES = {
    "hyg_cn": "hyg_global.json",
    "nap_cn": "nap_global.json",
    "hkrpg_cn": "hkrpg_global.json",
    "hk4e_cn": "hk4e_global.json",
    "bh3_cn": "bh3_global.json",
}

LANGUAGES = ("zh-cn", "en-us", "ja-jp", "ko-kr")


def normalize_language(matching_field: str) -> str:
    """Map `zh-cn`, `zh-cn-12345`, ... to its base language code."""
    value = (matching_field or "").strip().lower()
    for language in LANGUAGES:
        if value == language or value.startswith(language + "-"):
            return language
    return value[:5]


def is_diff_stats_present(stats: Any, version: str) -> bool:
    if not isinstance(stats, dict):
        return False
    entry = stats.get(version)
    if not isinstance(entry, dict) or not entry:
        return False
    return "compressed_size" in entry and "uncompressed_size" in entry


class NetworkSourceError(RuntimeError):
    pass


class HttpJsonSource:
    def __init__(self, cache_dir: Path | None):
        self.cache_dir = cache_dir

    def _read_cache(self, path: Path, url: str, error: Exception) -> dict[str, Any]:
        try:
            payload = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as cache_error:
            raise NetworkSourceError(
                f"Request failed for {url}: {error}; cache {path} is unreadable: {cache_error}"
            ) from error
        if not isinstance(payload, dict):
            raise NetworkSourceError(
                f"Request failed for {url}: {error}; cache {path} is not a JSON object"
            )
        print(
            f"warning: request failed for {url} ({error}); using local cache {path}",
            file=sys.stderr,
        )
        return payload

    def _write_cache(self, path: Path, payload: dict[str, Any]) -> None:
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(
                json.dumps(payload, ensure_ascii=False, indent=2) + "\n",
                encoding="utf-8",
            )
        except OSError as error:
            print(f"warning: failed to write cache {path}: {error}", file=sys.stderr)

    def get_json(
        self, url: str, *, method: str = "GET", cache_name: str | None = None
    ) -> dict[str, Any]:
        if not url.startswith("https://"):
            raise RuntimeError(f"Refusing non-HTTPS data source: {url}")
        request = urllib.request.Request(
            url,
            method=method,
            headers={
                "Accept": "application/json",
                "User-Agent": "TwintailLauncherCn-manifest-generator/1.0",
            },
        )
        cache_path = (
            self.cache_dir / cache_name
            if self.cache_dir is not None and cache_name
            else None
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                payload = json.load(response)
        except (
            urllib.error.HTTPError,
            urllib.error.URLError,
            OSError,
            json.JSONDecodeError,
        ) as error:
            if cache_path is not None and cache_path.exists():
                return self._read_cache(cache_path, url, error)
            raise NetworkSourceError(f"Request failed for {url}: {error}") from error
        if not isinstance(payload, dict):
            raise NetworkSourceError(f"Expected JSON object from {url}")
        if cache_path is not None:
            self._write_cache(cache_path, payload)
        return payload


def require_success(payload: dict[str, Any], what: str) -> dict[str, Any]:
    if payload.get("retcode") != 0:
        raise RuntimeError(
            f"{what} failed: retcode={payload.get('retcode')} message={payload.get('message')}"
        )
    data = payload.get("data")
    if not isinstance(data, dict):
        raise RuntimeError(f"{what} returned no data object")
    return data


def fetch_build(source: HttpJsonSource, branch: dict[str, Any], game_id: str, biz: str) -> dict[str, Any]:
    query = urllib.parse.urlencode(
        {
            "branch": branch["branch"],
            "package_id": branch["package_id"],
            "password": branch["password"],
            "plat_app": game_id,
            "tag": branch["tag"],
        }
    )
    payload = source.get_json(
        f"{DOWNLOADER_API}/getBuild?{query}",
        cache_name=f"cn_{biz}_build.json",
    )
    return require_success(payload, f"{biz} getBuild")


def fetch_patch(source: HttpJsonSource, branch: dict[str, Any], game_id: str, biz: str) -> dict[str, Any]:
    query = urllib.parse.urlencode(
        {
            "branch": branch["branch"],
            "package_id": branch["package_id"],
            "password": branch["password"],
            "plat_app": game_id,
            "tag": branch["tag"],
        }
    )
    # Official CN patch data can legitimately be empty or unavailable for titles
    # without a patch manifest (observed for hyg_cn/bh3_cn). An API response with
    # no manifests means no diff entries; do not invent any.
    payload = source.get_json(
        f"{DOWNLOADER_API}/getPatchBuild?{query}",
        method="POST",
        cache_name=f"cn_{biz}_patch.json",
    )
    data = require_success(payload, f"{biz} getPatchBuild")
    if not isinstance(data.get("manifests"), list):
        data = {"manifests": []}
    return data


def manifest_url(manifest: dict[str, Any]) -> str:
    return f"{manifest['manifest_download']['url_prefix']}/{manifest['manifest']['id']}"


def build_full_game_file(entry: dict[str, Any]) -> dict[str, Any]:
    stats = entry["stats"]
    return {
        "file_url": manifest_url(entry),
        "compressed_size": str(stats["compressed_size"]),
        "decompressed_size": str(stats["uncompressed_size"]),
        "file_hash": entry["manifest"]["checksum"],
        "file_path": entry["chunk_download"]["url_prefix"],
        "region_code": "",
    }


def build_full_audio_file(entry: dict[str, Any]) -> dict[str, Any]:
    stats = entry["stats"]
    return {
        "file_url": manifest_url(entry),
        "compressed_size": str(stats["compressed_size"]),
        "decompressed_size": str(stats["uncompressed_size"]),
        "file_hash": entry["manifest"]["checksum"],
        "file_path": entry["chunk_download"]["url_prefix"],
        "language": normalize_language(entry["matching_field"]),
        "region_code": "",
    }


def build_diff_game_file(entry: dict[str, Any], version: str) -> dict[str, Any]:
    stats = entry["stats"][version]
    return {
        "file_url": manifest_url(entry),
        "compressed_size": str(stats["compressed_size"]),
        "decompressed_size": str(stats["uncompressed_size"]),
        "file_hash": entry["manifest"]["checksum"],
        "file_path": entry["diff_download"]["url_prefix"],
        "diff_type": "ldiff",
        "original_version": version,
        "delete_files": [],
    }


def build_diff_audio_file(entry: dict[str, Any], version: str) -> dict[str, Any]:
    stats = entry["stats"][version]
    return {
        "file_url": manifest_url(entry),
        "compressed_size": str(stats["compressed_size"]),
        "decompressed_size": str(stats["uncompressed_size"]),
        "file_hash": entry["manifest"]["checksum"],
        "file_path": entry["diff_download"]["url_prefix"],
        "diff_type": "ldiff",
        "original_version": version,
        "language": normalize_language(entry["matching_field"]),
    }


def select_diff_prefix(
    patch_manifests: list[dict[str, Any]],
    category_types: dict[str, str],
    category_type: str,
    matching_field: str,
) -> str:
    for entry in patch_manifests:
        if category_types.get(entry["category_id"]) != category_type:
            continue
        if entry.get("matching_field") == matching_field:
            prefix = (entry.get("diff_download") or {}).get("url_prefix")
            if prefix:
                return prefix
    return ""


def build_extra(global_extra: dict[str, Any]) -> dict[str, Any]:
    extra = json.loads(json.dumps(global_extra))
    # CN pre-download is not exposed by the CN combo (all pre_download are null).
    extra["preload"] = {}
    return extra


def generate_manifest(
    biz: str,
    branch: dict[str, Any],
    game_id: str,
    launch_config: dict[str, Any],
    basic_info: dict[str, Any],
    game_info: dict[str, Any],
    build_data: dict[str, Any],
    patch_data: dict[str, Any],
    global_extra: dict[str, Any],
) -> dict[str, Any]:
    main = branch["main"]
    categories = {c["category_id"]: c for c in main["categories"]}
    category_types = {cid: c["type"] for cid, c in categories.items()}

    build_manifests = build_data.get("manifests") or []
    patch_manifests = patch_data.get("manifests") or []

    # Main game build section: matching_field == "game" among RESOURCE categories.
    build_resource = [
        entry
        for entry in build_manifests
        if category_types.get(entry["category_id"]) == "CATEGORY_TYPE_RESOURCE"
    ]
    build_audio = [
        entry
        for entry in build_manifests
        if category_types.get(entry["category_id"]) == "CATEGORY_TYPE_AUDIO"
    ]
    main_game_entry = next(
        (entry for entry in build_resource if entry.get("matching_field") == "game"),
        None,
    )
    if main_game_entry is None:
        raise RuntimeError(f"{biz}: build data has no main game manifest")

    full_game = [build_full_game_file(entry) for entry in build_resource]
    full_audio = [build_full_audio_file(entry) for entry in build_audio]

    diff_game: list[dict[str, Any]] = []
    diff_audio: list[dict[str, Any]] = []
    diff_tags = list(main.get("diff_tags") or [])

    for version in diff_tags:
        for entry in patch_manifests:
            kind = category_types.get(entry["category_id"])
            if kind == "CATEGORY_TYPE_RESOURCE":
                if is_diff_stats_present(entry.get("stats"), version):
                    diff_game.append(build_diff_game_file(entry, version))
            elif kind == "CATEGORY_TYPE_AUDIO":
                if is_diff_stats_present(entry.get("stats"), version):
                    diff_audio.append(build_diff_audio_file(entry, version))

    if diff_tags and patch_manifests:
        diff_list_url = {
            "game": select_diff_prefix(
                patch_manifests, category_types, "CATEGORY_TYPE_RESOURCE", "game"
            ),
            "en_us": select_diff_prefix(
                patch_manifests, category_types, "CATEGORY_TYPE_AUDIO", "en-us"
            ),
            "zh_cn": select_diff_prefix(
                patch_manifests, category_types, "CATEGORY_TYPE_AUDIO", "zh-cn"
            ),
            "ja_jp": select_diff_prefix(
                patch_manifests, category_types, "CATEGORY_TYPE_AUDIO", "ja-jp"
            ),
            "ko_kr": select_diff_prefix(
                patch_manifests, category_types, "CATEGORY_TYPE_AUDIO", "ko-kr"
            ),
        }
    else:
        diff_list_url = {"game": "", "en_us": "", "zh_cn": "", "ja_jp": "", "ko_kr": ""}

    backgrounds = basic_info.get("backgrounds") or []
    if backgrounds:
        first = backgrounds[0]
        game_background = (first.get("background") or {}).get("url", "")
        if first.get("type") == "BACKGROUND_TYPE_VIDEO":
            game_live_background = (first.get("video") or {}).get("url", "")
        else:
            game_live_background = ""
    else:
        game_background = ""
        game_live_background = ""

    icon_url = (((game_info.get("display") or {}).get("icon") or {}).get("url")) or ""
    assets = {
        "game_icon": icon_url,
        "game_background": game_background,
        "game_live_background": game_live_background,
    }

    tag = main["tag"]
    display_name = DISPLAY_NAMES.get(biz, f"{biz} (China)")
    versioned_name = f"{display_name.replace(' (China)', '')} {tag} (China)"

    metadata = {
        "versioned_name": versioned_name,
        "version": tag,
        "download_mode": launch_config.get("default_download_mode", "DOWNLOAD_MODE_CHUNK"),
        "game_hash": "",
        "index_file": "",
        "res_list_url": main_game_entry["chunk_download"]["url_prefix"],
        "diff_list_url": diff_list_url,
    }

    paths = {
        "audio_pkg_res_dir": launch_config.get("audio_pkg_res_dir", ""),
        "exe_filename": launch_config.get("exe_file_name", ""),
        "installation_dir": launch_config.get("installation_dir", ""),
        "screenshot_dir": launch_config.get("game_screenshot_dir", ""),
        "screenshot_dir_relative_to": SCREENSHOT_RELATIVE_TO.get(biz, "game_dir"),
    }

    return {
        "version": 1,
        "display_name": display_name,
        "biz": biz,
        "latest_version": tag,
        "game_versions": [
            {
                "metadata": metadata,
                "assets": assets,
                "game": {"full": full_game, "diff": diff_game},
                "audio": {"full": full_audio, "diff": diff_audio},
            }
        ],
        "paths": paths,
        "assets": assets,
        "telemetry_hosts": [],
        "extra": build_extra(global_extra),
    }


def read_existing_manifest_extra(path: Path, biz: str) -> dict[str, Any] | None:
    if not path.is_file():
        return None
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    if payload.get("biz") != biz:
        return None
    extra = payload.get("extra")
    return extra if isinstance(extra, dict) else None


def load_global_extras(
    source: HttpJsonSource, base_url: str, fallback_dirs: list[Path]
) -> dict[str, dict[str, Any]]:
    base = base_url.rstrip("/")
    if not base.startswith("https://"):
        raise RuntimeError(f"Global manifests source must be an HTTPS URL: {base_url}")
    extras: dict[str, dict[str, Any]] = {}
    for biz, filename in GLOBAL_EXTRA_FILES.items():
        url = f"{base}/{filename}"
        expected_global_biz = biz.removesuffix("_cn") + "_global"
        try:
            payload = source.get_json(url, cache_name=filename)
            if payload.get("biz") != expected_global_biz:
                raise RuntimeError(
                    f"Unexpected biz in {url}: {payload.get('biz')!r} != {expected_global_biz!r}"
                )
            extra = payload.get("extra")
            if not isinstance(extra, dict):
                raise RuntimeError(f"Missing extra object in {url}")
            extras[biz] = extra
            continue
        except NetworkSourceError as error:
            fallback_extra = None
            fallback_path = None
            for directory in fallback_dirs:
                candidate = directory / f"{biz}.json"
                fallback_extra = read_existing_manifest_extra(candidate, biz)
                if fallback_extra is not None:
                    fallback_path = candidate
                    break
            if fallback_extra is None or fallback_path is None:
                raise
            print(
                f"warning: {error}; using bundled baseline extra from {fallback_path}",
                file=sys.stderr,
            )
            extras[biz] = fallback_extra
    return extras


def find_existing_manifest(
    biz: str, directories: list[Path]
) -> Path | None:
    for directory in directories:
        candidate = directory / f"{biz}.json"
        try:
            payload = json.loads(candidate.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if payload.get("biz") == biz:
            return candidate
    return None


def has_bundled_manifests(directory: Path) -> bool:
    repo_file = directory / "repository.json"
    try:
        repository = json.loads(repo_file.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return False
    manifests = repository.get("manifests")
    if not isinstance(manifests, list) or not manifests:
        return False
    return any((directory / name).is_file() for name in manifests if isinstance(name, str))


def copy_bundled_manifests(source_dir: Path, output_dir: Path) -> None:
    if source_dir.resolve() == output_dir.resolve():
        return
    output_dir.mkdir(parents=True, exist_ok=True)
    repository = json.loads((source_dir / "repository.json").read_text(encoding="utf-8"))
    for name in [*repository.get("manifests", []), "repository.json"]:
        if not isinstance(name, str) or Path(name).name != name:
            continue
        source_file = source_dir / name
        if source_file.is_file():
            (output_dir / name).write_bytes(source_file.read_bytes())


def copy_existing_manifest(source_file: Path, target_file: Path) -> None:
    if source_file.resolve() == target_file.resolve():
        return
    target_file.parent.mkdir(parents=True, exist_ok=True)
    target_file.write_bytes(source_file.read_bytes())


def validate_https_url(biz: str, what: str, value: Any, *, allow_empty: bool = False) -> None:
    if allow_empty and value == "":
        return
    if not isinstance(value, str) or not value.startswith("https://"):
        raise RuntimeError(f"{biz}: {what} must be an HTTPS URL, got {value!r}")


def validate_manifest(manifest: dict[str, Any]) -> None:
    """Fail fast instead of emitting an unusable or local-file manifest."""
    biz = manifest["biz"]
    if manifest["extra"].get("preload") != {}:
        raise RuntimeError(f"{biz}: CN preload must be an empty object")
    if manifest["telemetry_hosts"] != []:
        raise RuntimeError(f"{biz}: CN telemetry_hosts must be empty")
    if not manifest["game_versions"]:
        raise RuntimeError(f"{biz}: no game versions generated")
    if not manifest["paths"]["exe_filename"]:
        raise RuntimeError(f"{biz}: missing executable path")
    if "file://" in json.dumps(manifest, ensure_ascii=False):
        raise RuntimeError(f"{biz}: manifest must not reference local files")
    assets = manifest.get("assets") or {}
    for field in ("game_icon", "game_background", "game_live_background"):
        validate_https_url(biz, f"assets.{field}", assets.get(field), allow_empty=True)
    for version in manifest["game_versions"]:
        metadata = version["metadata"]
        validate_https_url(biz, "metadata.res_list_url", metadata.get("res_list_url"))
        for key, value in (metadata.get("diff_list_url") or {}).items():
            validate_https_url(biz, f"metadata.diff_list_url.{key}", value, allow_empty=True)
        version_assets = version.get("assets") or {}
        for field in ("game_icon", "game_background", "game_live_background"):
            validate_https_url(
                biz, f"version.assets.{field}", version_assets.get(field), allow_empty=True
            )
        for section in (version["game"], version["audio"]):
            for key in ("full", "diff"):
                for entry in section[key]:
                    for field in (
                        "file_url",
                        "compressed_size",
                        "decompressed_size",
                        "file_hash",
                        "file_path",
                    ):
                        value = entry.get(field)
                        if not isinstance(value, str) or not value:
                            raise RuntimeError(f"{biz}: empty {field} in {key} entry")
                    validate_https_url(biz, f"{key}.file_url", entry["file_url"])
                    validate_https_url(biz, f"{key}.file_path", entry["file_path"])
                    for size_field in ("compressed_size", "decompressed_size"):
                        if not entry[size_field].isdigit() or int(entry[size_field]) <= 0:
                            raise RuntimeError(
                                f"{biz}: invalid {size_field} in {key} entry: {entry[size_field]}"
                            )
    print(
        f"validated {biz}: latest={manifest['latest_version']} "
        f"game_full={len(manifest['game_versions'][0]['game']['full'])} "
        f"audio_full={len(manifest['game_versions'][0]['audio']['full'])} "
        f"game_diff={len(manifest['game_versions'][0]['game']['diff'])} "
        f"audio_diff={len(manifest['game_versions'][0]['audio']['diff'])}"
    )


def main() -> int:
    script_dir = Path(__file__).resolve().parent
    bundled_dir = script_dir.parent / "game-manifests-cn"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output",
        type=Path,
        default=bundled_dir,
        help="Output directory for repository.json and generated manifests",
    )
    parser.add_argument(
        "--cache-dir",
        type=Path,
        default=script_dir.parent / ".cache" / "cn",
        help="Local cache directory for raw API/GitHub responses; used when network is unavailable",
    )
    parser.add_argument(
        "--global-manifests-base-url",
        type=str,
        default=DEFAULT_GLOBAL_MANIFESTS_BASE_URL,
        help="HTTPS base URL for upstream <biz>_global.json manifests on GitHub",
    )
    args = parser.parse_args()

    output_dir: Path = args.output
    fallback_dirs = [output_dir, bundled_dir]
    source = HttpJsonSource(args.cache_dir)
    try:
        combo = require_success(
            source.get_json(COMBO_URL, cache_name="cn_combo.json"), "CN combo"
        )
        basic = require_success(
            source.get_json(BASIC_URL, cache_name="cn_basic.json"), "CN basic info"
        )
        games = require_success(
            source.get_json(GAMES_URL, cache_name="cn_games.json"), "CN games"
        )
    except NetworkSourceError as error:
        source_dir = next(
            (directory for directory in fallback_dirs if has_bundled_manifests(directory)),
            None,
        )
        if source_dir is not None:
            copy_bundled_manifests(source_dir, output_dir)
            print(
                f"warning: {error}; network and cache unavailable, "
                f"keeping existing bundled China manifests from {source_dir}",
                file=sys.stderr,
            )
            return 0
        raise

    launch_configs = {item["game"]["biz"]: item for item in combo.get("launch_configs", [])}
    basic_by_biz = {
        item["game"]["biz"]: item for item in basic.get("game_info_list", [])
    }
    games_by_biz = {item["biz"]: item for item in games.get("games", [])}
    global_extras = load_global_extras(
        source, args.global_manifests_base_url, fallback_dirs
    )

    output_dir.mkdir(parents=True, exist_ok=True)
    generated: list[str] = []

    for branch in combo.get("game_branches", []):
        biz = branch["game"]["biz"]
        game_id = branch["game"]["id"]
        filename = f"{biz}.json"
        if biz not in launch_configs or biz not in basic_by_biz or biz not in games_by_biz:
            print(f"skip {biz}: missing basic/launch/game metadata", file=sys.stderr)
            continue
        try:
            build_data = fetch_build(source, branch["main"], game_id, biz)
        except RuntimeError as error:
            existing = find_existing_manifest(biz, fallback_dirs)
            if existing is not None:
                copy_existing_manifest(existing, output_dir / filename)
                generated.append(filename)
                print(
                    f"warning: {biz}: {error}; keeping existing manifest {existing}",
                    file=sys.stderr,
                )
                continue
            print(f"skip {biz}: {error}", file=sys.stderr)
            continue
        if not isinstance(build_data.get("manifests"), list) or not build_data["manifests"]:
            # No downloadable build data (e.g. abc_cn): never emit an
            # installable manifest without real build entries.
            print(f"skip {biz}: no build manifests", file=sys.stderr)
            continue
        try:
            patch_data = fetch_patch(source, branch["main"], game_id, biz)
        except NetworkSourceError as error:
            existing = find_existing_manifest(biz, fallback_dirs)
            if existing is not None:
                copy_existing_manifest(existing, output_dir / filename)
                generated.append(filename)
                print(
                    f"warning: {biz}: {error}; keeping existing manifest {existing}",
                    file=sys.stderr,
                )
                continue
            print(f"skip patch for {biz}: {error}", file=sys.stderr)
            patch_data = {"manifests": []}
        except RuntimeError as error:
            print(f"skip patch for {biz}: {error}", file=sys.stderr)
            patch_data = {"manifests": []}

        manifest = generate_manifest(
            biz=biz,
            branch=branch,
            game_id=game_id,
            launch_config=launch_configs[biz],
            basic_info=basic_by_biz[biz],
            game_info=games_by_biz[biz],
            build_data=build_data,
            patch_data=patch_data,
            global_extra=global_extras[biz],
        )
        validate_manifest(manifest)
        with (output_dir / filename).open("w", encoding="utf-8") as handle:
            json.dump(manifest, handle, ensure_ascii=False, indent=2)
            handle.write("\n")
        generated.append(filename)
        latest = manifest["game_versions"][0]
        print(
            f"{filename}: build game={len(latest['game']['full'])} "
            f"audio={len(latest['audio']['full'])} "
            f"diff_game={len(latest['game']['diff'])} "
            f"diff_audio={len(latest['audio']['diff'])}"
        )

    repository = {
        "name": "Official China game manifests",
        "description": (
            "China game manifests generated from official miHoYo/HoYoverse China "
            "launcher APIs for TwintailLauncher."
        ),
        "maintainers": ["local"],
        "manifests": generated,
    }
    with (output_dir / "repository.json").open("w", encoding="utf-8") as handle:
        json.dump(repository, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    print(f"Wrote {len(generated)} manifests to {output_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
