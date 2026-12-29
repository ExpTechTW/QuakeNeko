#!/usr/bin/env python3
"""Builds `data/tsunami/stations.tsv.gz`: tide gauges and deep-sea pressure gauges.

Usage:
    python3 -I tool/data/tsunami/stations.py FOLDER

FOLDER holds what the three services gave:
    ioc.json       https://www.ioc-sealevelmonitoring.org/service.php?query=stationlist&showall=a
    dart.xml       https://www.ndbc.noaa.gov/activestations.xml
    jma_tide.html  https://www.data.jma.go.jp/kaiyou/db/tide/suisan/station.php
Needs only the standard library. What the file holds is in `data/tsunami/README.md`;
the reader is `crates/qn-tsunami/src/coast.rs`.
"""

from __future__ import annotations

import argparse
import gzip
import json
import math
import pathlib
import re
import xml.etree.ElementTree as ElementTree

ROOT = pathlib.Path(__file__).resolve().parents[3]
OUT = ROOT / "data" / "tsunami" / "stations.tsv.gz"

# Gauges of one network that are closer than this are one place, km.
SAME_KM = 1.0
# A gauge of the IOC list that is closer than this to one of JMA is the same, km.
SAME_JMA_KM = 3.0

# A buoy of the IOC list that is closer than this to one of NOAA is the same, km: a
# buoy is moored again every year or two, never at quite the same place.
SAME_BUOY_KM = 40.0

# Names of the gauges in Taiwan by their code in the IOC list.
TAIWAN = {
    "tanp": "安平", "tboz": "箔子寮", "tche": "成功", "tcim": "七美", "tdan": "淡海",
    "tdas": "淡水", "tdaw": "大武", "tdog": "東石", "tdoj": "東吉島", "tdon": "東港",
    "tdos": "東沙島", "tfan": "枋寮", "tfug": "富岡", "tful": "福隆", "thep": "和平港",
    "thou": "後壁湖", "thsi": "新竹", "thua": "花蓮", "tjhu": "竹圍", "tjia": "將軍",
    "tjib": "吉貝", "tkao": "高雄", "tkee": "基隆", "tlan": "蘭嶼", "tlia": "料羅灣",
    "tlin": "麟山鼻", "tlon": "龍洞", "tluk": "鹿港", "tlyu": "綠島", "tmai": "麥寮",
    "tmat": "馬祖", "tnan": "南沙太平島", "tpen": "澎湖", "tshi": "石梯", "tshu": "水頭",
    "tsic": "四草", "tsua": "蘇澳", "tsyu": "蟳廣嘴", "ttai": "臺中港", "twai": "外埔",
    "twun": "塭港", "twus": "烏石", "txig": "小港", "txil": "小琉球", "tyon": "永安",
    "tzha": "長潭里",
}  # fmt: skip
# Two of them are misspelt there.
RESPELT = {"tboz": "Boziliao", "tdaw": "Dawu"}

# ISO 3166-1 alpha-2 codes for the country names of the IOC list.
COUNTRIES = {
    "Anguilla": "AI", "Antarctica": "AQ", "Antigua, Barbuda & Redonda": "AG", "Argentina": "AR",
    "Australia": "AU", "Bahamas/Bahama Islands": "BS", "Bangladesh": "BD", "Barbados": "BB",
    "Belgium": "BE", "Belize": "BZ", "Bermudas": "BM", "Brasil": "BR",
    "British Virgin Islands; U.K.": "VG", "Cabo Verde, islas del": "CV", "Canada": "CA",
    "Cayman Islands": "KY", "Chile": "CL", "China": "CN", "Colombia": "CO", "Cook Islands": "CK",
    "Costa Rica": "CR", "Croatia": "HR", "Curaçao": "CW", "Cyprus": "CY", "Denmark": "DK",
    "Dominica island": "DM", "Dominican Republic": "DO", "Ecuador": "EC", "Egypt": "EG",
    "El Salvador": "SV", "Fiji Islands": "FJ", "France": "FR", "Germany": "DE", "Ghana": "GH",
    "Greece": "GR", "Greenland": "GL", "Grenada": "GD", "Guam": "GU", "Guatemala": "GT",
    "Hawaii; U.S.A.": "US", "Haïti": "HT", "Hong Kong - China": "HK", "Iceland": "IS",
    "India": "IN", "Indonesia": "ID", "Ireland": "IE", "Italy": "IT", "Jamaica": "JM",
    "Japan": "JP", "Jordan": "JO", "Kenya": "KE", "Kiribati": "KI",
    "Korea, Southern [Han Kook]": "KR", "Kuwait": "KW", "Lebanon": "LB", "Madagascar": "MG",
    "Malaysia": "MY", "Maldive Islands": "MV", "Mariana Islands": "MP", "Marshall Islands": "MH",
    "Martinique": "MQ", "Mauritius": "MU", "Mexico": "MX", "Micronesia": "FM", "Monaco": "MC",
    "Montserrat": "MS", "Nauru": "NR", "Netherlands": "NL", "New Zealand": "NZ", "Nicaragua": "NI",
    "Niue": "NU", "Norfolk Island": "NF", "Norway": "NO", "Oman": "OM", "Palau Islands": "PW",
    "Panamá": "PA", "Papua New Guinea": "PG", "Perú": "PE", "Philippines": "PH",
    "Pitcairn Island(s)": "PN", "Polynésie Française (French Polynesia)": "PF", "Portugal": "PT",
    "Puerto Rico; U.S.A.": "PR", "Romania": "RO", "Russia": "RU", "Saint Lucia": "LC",
    "Saint Vincent & Grenadines": "VC", "Saint-Helena, isles of": "SH",
    "Samoa, Independent State of Western": "WS", "Samoa; U.S.A.": "AS", "Seychelles": "SC",
    "Solomon Islands": "SB", "South-Africa": "ZA", "Spain": "ES", "Sri Lanka": "LK",
    "Sweden": "SE", "Sénégal": "SN", "Taiwan (Province of China)": "TW", "Thailand": "TH",
    "Tonga Island": "TO", "Trinidad & Tobago": "TT", "Turkey": "TR", "Turks & Caicos Islands": "TC",
    "Tuvalu Islands": "TV", "UK": "GB", "USA": "US", "Vanuatu": "VU", "Viet Nam": "VN",
}  # fmt: skip


def km(a, b) -> float:
    east = (a["lon"] - b["lon"] + 180) % 360 - 180
    return math.hypot(a["lat"] - b["lat"], east * math.cos(math.radians(a["lat"]))) * 111.195


def ioc(path: pathlib.Path):
    first = {}
    for row in json.loads(path.read_text(encoding="utf-8")):
        first.setdefault(row["Code"], row)
    kept = []
    # The shortest code of a place is that of its first sensor.
    for code, row in sorted(first.items(), key=lambda item: (len(item[0]), item[0])):
        country = COUNTRIES[row["countryname"]]
        name = RESPELT.get(code) or " ".join(row["Location"].replace("_", " ").replace(",", ", ").split())
        station = {"id": f"ioc-{code}", "lat": float(row["Lat"]), "lon": float(row["Lon"]), "country": country}
        local = TAIWAN[code] if country == "TW" else ""
        kind = "dart" if name.startswith("DART ") else "tide"
        station |= {"name": local or name, "name_en": name if local else "", "kind": kind}
        if all(km(station, other) >= SAME_KM for other in kept):
            kept.append(station)
    return kept


def jma(path: pathlib.Path):
    row = re.compile(
        r"""<tr\s+class="mtx"><td>\d+</td>\s*<td>(\w+)</td><td><a[^>]*>([^<]+)</a></td>"""
        r"""\s*<td>(\d+)゜(\d+)'</td>\s*<td>(\d+)゜(\d+)'</td>"""
    )
    for code, name, *angle in row.findall(path.read_text(encoding="utf-8")):
        lat, lat_minutes, lon, lon_minutes = map(int, angle)
        yield {
            "id": f"jma-{code}",
            "lat": lat + lat_minutes / 60,
            "lon": lon + lon_minutes / 60,
            "country": "JP",
            "name": name.strip(),
            "name_en": "",
            "kind": "tide",
        }


def dart(path: pathlib.Path):
    for row in ElementTree.parse(path).getroot().iter("station"):
        if row.get("type") == "dart":
            key = row.get("id")
            yield {
                "id": f"dart-{key}",
                "lat": float(row.get("lat")),
                "lon": float(row.get("lon")),
                "country": "",
                "name": f"DART {key}",
                "name_en": "",
                "kind": "dart",
            }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=pathlib.Path)
    folder = parser.parse_args().folder
    japan = list(jma(folder / "jma_tide.html"))
    deep = list(dart(folder / "dart.xml"))
    others = []
    for station in ioc(folder / "ioc.json"):
        if station["kind"] == "dart" and any(km(station, d) < SAME_BUOY_KM for d in deep):
            continue
        same = min(japan, key=lambda j: km(station, j))
        if station["country"] == "JP" and km(station, same) < SAME_JMA_KM:
            same["name_en"] = same["name_en"] or station["name"]
        else:
            others.append(station)
    counts = {"JMA": len(japan), "IOC": len(others), "DART": len(deep)}
    if min(counts.values()) < 50:
        raise SystemExit(f"{folder}: too few stations: {counts}")
    rows = ["# id\tkind\tcountry\tlat\tlon\tname\tname_en"]
    for s in japan + others + deep:
        rows.append(f"{s['id']}\t{s['kind']}\t{s['country']}\t{s['lat']:.4f}\t{s['lon']:.4f}\t{s['name']}\t{s['name_en']}")
    OUT.write_bytes(gzip.compress(("\n".join(rows) + "\n").encode(), 9, mtime=0))
    print(f"{OUT.name}: {OUT.stat().st_size / 1e3:.0f} kB, {counts}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
