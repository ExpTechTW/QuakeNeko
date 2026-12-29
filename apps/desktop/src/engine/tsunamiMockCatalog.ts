import type { TsunamiCatalog, TsunamiModel, TsunamiScaling } from "./tsunami.ts"

/** The models as the engine lists them, for the mock and the tests. */

const TOHOKU = "Goto, Ogawa, Shuto & Imamura (1997), IOC Manuals and Guides 35"

function model(
  id: TsunamiModel["id"],
  name: string,
  institute: string,
  countries: string[],
  equations: TsunamiModel["equations"],
  reference: string
): TsunamiModel {
  const linear = equations === "linear_shallow_water"
  return {
    id,
    name,
    institute,
    countries,
    equations,
    inundation: !linear,
    friction: !linear,
    coriolis: true,
    reference,
    url: "",
  }
}

function scaling(
  id: string,
  name: string,
  setting: TsunamiScaling["setting"]
): TsunamiScaling {
  return { id, name, reference: "", setting }
}

const NONLINEAR = "nonlinear_shallow_water"
const LINEAR = "linear_shallow_water"

export const MOCK_CATALOG: TsunamiCatalog = {
  models: [
    model(
      "tunami_n2",
      "TUNAMI-N2",
      "Tohoku University",
      ["JP"],
      NONLINEAR,
      TOHOKU
    ),
    model(
      "tunami_f1",
      "TUNAMI-F1",
      "Tohoku University",
      ["JP"],
      LINEAR,
      TOHOKU
    ),
    model(
      "jagurs",
      "JAGURS",
      "JAMSTEC, ANU, URS",
      ["JP", "AU"],
      "boussinesq",
      "Baba et al. (2015), Pure Appl. Geophys. 172, 3455"
    ),
    model(
      "comcot",
      "COMCOT",
      "Cornell University, GNS Science",
      ["US", "NZ"],
      NONLINEAR,
      "Wang (2009), COMCOT user manual v1.7"
    ),
    model(
      "most",
      "MOST",
      "NOAA PMEL",
      ["US"],
      NONLINEAR,
      "Titov & Synolakis (1998)"
    ),
    model(
      "geo_claw",
      "GeoClaw",
      "University of Washington",
      ["US"],
      NONLINEAR,
      "LeVeque, George & Berger (2011), Acta Numerica 20, 211"
    ),
    model(
      "hy_sea",
      "Tsunami-HySEA",
      "Universidad de Málaga",
      ["ES"],
      NONLINEAR,
      "Macías et al. (2017), Pure Appl. Geophys. 174, 3147"
    ),
    model(
      "easy_wave",
      "easyWave",
      "GFZ Potsdam",
      ["DE"],
      LINEAR,
      "Christgau et al. (2014)"
    ),
  ],
  scalings: [
    scaling("strasser_interface", "Strasser et al. (2010)", "interface"),
    scaling("allen_hayes_interface", "Allen & Hayes (2017)", "interface"),
    scaling("thingbaijam_interface", "Thingbaijam et al. (2017)", "interface"),
    scaling("murotani", "Murotani et al. (2013)", "interface"),
    scaling("strasser_intraslab", "Strasser et al. (2010)", "intraslab"),
    scaling("allen_hayes_intraslab", "Allen & Hayes (2017)", "intraslab"),
    scaling("blaser_reverse", "Blaser et al. (2010)", "reverse"),
    scaling("wells_coppersmith", "Wells & Coppersmith (1994)", "crustal"),
    scaling("yen_ma", "Yen & Ma (2011)", "collision"),
  ],
}
