import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { setTranslations } from "../src/utils/i18n.ts";
import { gameBizForInstall, localizeGameName } from "../src/utils/gameNames.ts";

function loadLocale(code: string): Record<string, any> {
    const url = new URL(`../src-tauri/resources/locales/${code}.json`, import.meta.url);
    return JSON.parse(readFileSync(url, "utf8"));
}

const en = loadLocale("en_US");
const zhHans = loadLocale("zh_Hans_CN");
const zhHant = loadLocale("zh_Hant_TW");

test("Chinese locale localizes China entries independently", () => {
    setTranslations(zhHans, en);

    assert.equal(localizeGameName("hk4e_cn", "YuanShen (China)"), "原神");
    assert.equal(localizeGameName("hk4e_cn", "YuanShen 7.3.0 (China)"), "原神");
    assert.equal(localizeGameName("hkrpg_cn", "Honkai: StarRail (China)"), "崩坏：星穹铁道");
    assert.equal(localizeGameName("hkrpg_cn", "Honkai: StarRail 4.7.0 (China)"), "崩坏：星穹铁道");
});

test("Global entries stay unchanged in Chinese locale", () => {
    setTranslations(zhHans, en);

    assert.equal(localizeGameName("hk4e_global", "GenshinImpact (Global)"), "GenshinImpact (Global)");
    assert.equal(localizeGameName("hkrpg_global", "Honkai: StarRail (Global)"), "Honkai: StarRail (Global)");
    assert.equal(localizeGameName("hk4e_global", "GenshinImpact 7.3.0 (Global)"), "GenshinImpact 7.3.0 (Global)");
});

test("English locale keeps China manifest names unchanged", () => {
    setTranslations(en, en);

    assert.equal(localizeGameName("hk4e_cn", "YuanShen (China)"), "YuanShen (China)");
    assert.equal(localizeGameName("hkrpg_cn", "Honkai: StarRail 4.7.0 (China)"), "Honkai: StarRail 4.7.0 (China)");
});

test("Unknown China biz falls back to the original name", () => {
    setTranslations(zhHans, en);

    assert.equal(localizeGameName("unknown_cn", "Unknown (China)"), "Unknown (China)");
    assert.equal(localizeGameName("", "Unknown"), "Unknown");
    assert.equal(localizeGameName("hk4e_cn", ""), "");
});

test("Traditional Chinese locale has its own localized names", () => {
    setTranslations(zhHant, en);

    assert.equal(localizeGameName("hk4e_cn", "YuanShen (China)"), "原神");
    assert.equal(localizeGameName("hkrpg_cn", "Honkai: StarRail (China)"), "崩壞：星穹鐵道");
});

test("Install biz resolution matches manifest id", () => {
    const gamesinfo = [
        { id: "m-global", manifest_id: "m-global", biz: "hk4e_global" },
        { id: "m-cn", manifest_id: "m-cn", biz: "hk4e_cn" },
    ];

    assert.equal(gameBizForInstall({ manifest_id: "m-cn", name: "YuanShen 7.3.0 (China)" }, gamesinfo), "hk4e_cn");
    assert.equal(gameBizForInstall({ manifest_id: "m-missing" }, gamesinfo), "");
});
