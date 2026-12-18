import { translateOptional } from "./i18n.ts";

/**
 * Resolve the display name of a game entry.
 *
 * Global entries always keep the name from their manifest. Only China
 * (`*_cn`) entries are localized, using an independent locale entry keyed by
 * the exact biz id. This keeps Global and China names decoupled and never
 * derives one region's name from the other's.
 */
export function localizeGameName(
    biz: string | null | undefined,
    rawName: string | null | undefined,
): string {
    const raw = rawName ?? "";
    if (!raw || !biz || !biz.endsWith("_cn")) return raw;
    const localized = translateOptional(`game_info.game_names.${biz}`);
    return localized && localized.trim() ? localized : raw;
}

/**
 * Find the biz id for an installation by matching its manifest id against the
 * loaded game manifests.
 */
export function gameBizForInstall(
    install: any,
    gamesinfo: Array<Record<string, any>> | null | undefined,
): string {
    if (!install) return "";
    if (typeof install.biz === "string" && install.biz) return install.biz;
    if (!install.manifest_id || !gamesinfo) return "";
    const game = gamesinfo.find(
        (g: any) => g.manifest_id === install.manifest_id || g.id === install.manifest_id,
    );
    return typeof game?.biz === "string" ? game.biz : "";
}
