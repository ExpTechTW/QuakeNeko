//! FDSN response parsers on real fixtures (EarthScope, USGS) and on
//! hand-crafted edge cases.

mod common;

use common::fixture_str;
use qn_core::time::from_ymdhms;
use qn_core::{Nslc, ResponseUnits};
use qn_net::{FdsnError, parse_event_text, parse_station_text, parse_station_xml};

#[test]
fn station_text_channel_level() {
    let s = parse_station_text(&fixture_str("fdsn/station_channel.txt")).unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].id.to_string(), "IU.ANMO");
    assert_eq!(s[1].id.to_string(), "TW.NACB");
    assert_eq!(
        (s[0].lat, s[0].lon, s[0].elev_m),
        (34.94591, -106.4572, 1632.7)
    );
    assert_eq!(s[0].channels.len(), 6);
    assert_eq!(s[1].channels.len(), 3);
    let n: Vec<String> = s[0].nslcs().iter().map(Nslc::to_string).collect();
    assert_eq!(
        n,
        vec![
            "IU.ANMO.00.BH1",
            "IU.ANMO.00.BH2",
            "IU.ANMO.00.BHZ",
            "IU.ANMO.10.BH1",
            "IU.ANMO.10.BH2",
            "IU.ANMO.10.BHZ"
        ]
    );
    let bh1 = &s[0].channels[0];
    assert_eq!(
        (bh1.azimuth, bh1.dip, bh1.depth_m, bh1.rate),
        (156.0, 0.0, 188.0, 40.0)
    );
    assert_eq!(bh1.sensitivity, Some(1.98475e9));
    assert_eq!(bh1.sensitivity_freq, Some(0.02));
    assert_eq!(bh1.units, ResponseUnits::Velocity);
    assert_eq!(bh1.start, Some(from_ymdhms(2018, 7, 9, 20, 45, 0.0)));
    assert_eq!(bh1.end, None);
    let z10 = s[0]
        .channel(&Nslc::new("IU", "ANMO", "10", "BHZ"), None)
        .unwrap();
    assert_eq!(
        (z10.depth_m, z10.dip, z10.sensitivity),
        (146.0, -90.0, Some(2.45954e9))
    );
    let nacb = s[1]
        .channel(&Nslc::new("TW", "NACB", "", "BHZ"), None)
        .unwrap();
    assert_eq!(
        (nacb.loc.as_str(), nacb.rate, nacb.sensitivity),
        ("", 20.0, Some(2.50877e9))
    );
    assert_eq!(nacb.units, ResponseUnits::Velocity); // "M/S"
}

#[test]
fn station_text_station_level() {
    let s = parse_station_text(&fixture_str("fdsn/station_station.txt")).unwrap();
    assert_eq!(s.len(), 21);
    assert!(s.iter().all(|s| s.id.net == "TW" && s.channels.is_empty()));
    let lyub = s.iter().find(|s| s.id.sta == "LYUB").unwrap();
    assert_eq!(
        (lyub.lat, lyub.lon, lyub.elev_m),
        (22.0485, 121.5121, 45.3),
        "latest epoch"
    );
    assert_eq!(lyub.name, "Lanyu");
    let nacb = s.iter().find(|s| s.id.sta == "NACB").unwrap();
    assert_eq!(
        (nacb.lat, nacb.lon, nacb.elev_m, nacb.name.as_str()),
        (24.1738, 121.594704, 130.0, "Ninganchiao")
    );
    assert_eq!(s[0].id.sta, "ANPB", "first-seen order");
}

#[test]
fn stationxml_real_response() {
    let s = parse_station_xml(&fixture_str("fdsn/anmo_response.xml")).unwrap();
    assert_eq!(s.len(), 1);
    let st = &s[0];
    assert_eq!(st.id.to_string(), "IU.ANMO");
    assert_eq!((st.lat, st.lon, st.elev_m), (34.94591, -106.4572, 1820.0));
    assert_eq!(st.name, "Albuquerque, New Mexico, USA");
    assert_eq!(st.channels.len(), 1);
    let c = &st.channels[0];
    assert_eq!((c.loc.as_str(), c.cha.as_str()), ("00", "BHZ"));
    assert_eq!(
        (c.rate, c.depth_m, c.azimuth, c.dip),
        (40.0, 188.0, 0.0, -90.0)
    );
    assert_eq!(c.start, Some(from_ymdhms(2018, 7, 9, 20, 45, 0.0)));
    assert_eq!(c.end, None);
    assert_eq!(c.sensitivity, Some(1.98475e9));
    assert_eq!(c.sensitivity_freq, Some(0.02));
    assert_eq!(c.units, ResponseUnits::Velocity);
    let p = c.paz.as_ref().unwrap();
    assert!(!p.hertz);
    assert_eq!(p.zeros.len(), 8);
    assert_eq!(p.poles.len(), 13);
    assert_eq!((p.zeros[2].re, p.zeros[2].im), (-22.005, 0.0));
    assert_eq!((p.zeros[6].re, p.zeros[6].im), (-464.915, -759.775));
    assert_eq!((p.poles[0].re, p.poles[0].im), (-0.01229, -0.0124));
    assert_eq!((p.poles[12].re, p.poles[12].im), (-93.102, 913.905));
    assert_eq!((p.normalization, p.normalization_freq), (5.03773e14, 0.02));
    assert_eq!((p.sensitivity, p.sensitivity_freq), (1.98475e9, 0.02));
    assert_eq!(p.input_units, ResponseUnits::Velocity);
    // A0 normalises the stage at its normalisation frequency.
    let g = p.eval(0.02).norm();
    assert!((g - 1.0).abs() < 1e-3, "|H(0.02 Hz)| = {g}");
    assert!((p.response(0.02).norm() / 1.98475e9 - 1.0).abs() < 1e-3);
}

#[test]
fn stationxml_without_sensitivity_uses_stage_gains() {
    let xml = fixture_str("fdsn/anmo_response.xml");
    let a = xml.find("<InstrumentSensitivity>").unwrap();
    let b = xml.find("</InstrumentSensitivity>").unwrap() + "</InstrumentSensitivity>".len();
    let stripped = format!("{}{}", &xml[..a], &xml[b..]);
    let s = parse_station_xml(&stripped).unwrap();
    let c = &s[0].channels[0];
    assert_eq!(c.sensitivity, Some(1183.0 * 1_677_720.0 * 1.0));
    assert_eq!(c.sensitivity_freq, Some(0.02));
    assert_eq!(
        c.units,
        ResponseUnits::Velocity,
        "from the PolesZeros input units"
    );
    assert_eq!(c.paz.as_ref().unwrap().sensitivity, 1183.0 * 1_677_720.0);
}

/// The sensitivity comes in counts per SI unit whatever unit the document
/// or the table names.
#[test]
fn sensitivities_are_per_si_unit() {
    let xml = fixture_str("fdsn/anmo_response.xml");
    let named = xml.matches("<Name>m/s</Name>").count();
    assert!(named >= 2, "{named}");
    let si = parse_station_xml(&xml)
        .unwrap()
        .remove(0)
        .channels
        .remove(0);
    for (name, per_si) in [("nm/s", 1e9), ("CM/S", 1e2)] {
        let xml = xml.replace("<Name>m/s</Name>", &format!("<Name>{name}</Name>"));
        let c = parse_station_xml(&xml)
            .unwrap()
            .remove(0)
            .channels
            .remove(0);
        assert_eq!(c.units, ResponseUnits::Velocity);
        assert_eq!(c.sensitivity, si.sensitivity.map(|s| s * per_si));
        let (paz, si_paz) = (c.paz.unwrap(), si.paz.clone().unwrap());
        assert_eq!(paz.input_units, ResponseUnits::Velocity);
        assert_eq!(paz.sensitivity, si_paz.sensitivity * per_si);
        assert_eq!(paz.normalization, si_paz.normalization);
    }

    let row = |units: &str| {
        format!("XX|A||HNZ|23.5|121|10|0|0|-90|x|2500|1|{units}|100|2020-01-01T00:00:00|\n")
    };
    for (name, sensitivity) in [("m/s**2", 2_500.0), ("cm/s**2", 250_000.0)] {
        let c = parse_station_text(&row(name))
            .unwrap()
            .remove(0)
            .channels
            .remove(0);
        assert_eq!(c.units, ResponseUnits::Acceleration);
        assert_eq!(c.sensitivity, Some(sensitivity), "{name}");
    }
}

const HANDMADE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<q:FDSNStationXML xmlns:q="http://www.fdsn.org/xml/station/1" schemaVersion="1.1">
 <q:Source>test</q:Source>
 <q:Network code="XX">
  <q:Station code="HZ" startDate="2020-01-01T00:00:00">
   <q:Latitude>23.5</q:Latitude><q:Longitude>121.0</q:Longitude><q:Elevation>100</q:Elevation>
   <q:Site><q:Name>Caf&#233; &amp; Bar</q:Name></q:Site>
   <q:Channel code="HHZ" locationCode="" startDate="2020-01-01T00:00:00" endDate="2021-01-01T00:00:00">
    <q:Latitude>23.5</q:Latitude><q:Longitude>121.0</q:Longitude><q:Elevation>100</q:Elevation>
    <q:Depth>0</q:Depth><q:Azimuth>0</q:Azimuth><q:Dip>-90</q:Dip><q:SampleRate>100</q:SampleRate>
    <q:Response>
     <q:InstrumentSensitivity><q:Value>4E8</q:Value><q:Frequency>1</q:Frequency>
      <q:InputUnits><q:Name>M/S**2</q:Name></q:InputUnits></q:InstrumentSensitivity>
     <q:Stage number="1"><q:PolesZeros>
       <q:InputUnits><q:Name>M/S**2</q:Name></q:InputUnits>
       <q:PzTransferFunctionType>DIGITAL (Z-TRANSFORM)</q:PzTransferFunctionType>
       <q:NormalizationFactor>9</q:NormalizationFactor><q:NormalizationFrequency>9</q:NormalizationFrequency>
       <q:Zero number="0"><q:Real>9</q:Real><q:Imaginary>9</q:Imaginary></q:Zero>
     </q:PolesZeros></q:Stage>
     <q:Stage number="2"><q:PolesZeros>
       <q:PzTransferFunctionType>LAPLACE (HERTZ)</q:PzTransferFunctionType>
       <q:NormalizationFactor>1.5</q:NormalizationFactor><q:NormalizationFrequency>1</q:NormalizationFrequency>
       <q:Pole number="0"><q:Real>-0.5</q:Real><q:Imaginary>0.25</q:Imaginary></q:Pole>
       <q:Pole number="1"><q:Real>-0.5</q:Real><q:Imaginary>-0.25</q:Imaginary></q:Pole>
     </q:PolesZeros></q:Stage>
     <q:Stage number="3"><q:PolesZeros>
       <q:PzTransferFunctionType>LAPLACE (RADIANS/SECOND)</q:PzTransferFunctionType>
       <q:NormalizationFactor>7</q:NormalizationFactor><q:NormalizationFrequency>7</q:NormalizationFrequency>
     </q:PolesZeros></q:Stage>
    </q:Response>
   </q:Channel>
   <q:Channel code="HHN" locationCode="00" startDate="2020-01-01T00:00:00"><q:SampleRate>100</q:SampleRate></q:Channel>
  </q:Station>
 </q:Network>
 <q:Network code="XX">
  <q:Station code="HZ"><q:Latitude>23.6</q:Latitude><q:Longitude>121.1</q:Longitude><q:Elevation>1</q:Elevation>
   <q:Channel code="HHZ" locationCode="" startDate="2021-01-01T00:00:00"><q:SampleRate>200</q:SampleRate></q:Channel>
  </q:Station>
  <q:Station code="EMPTY"/>
 </q:Network>
</q:FDSNStationXML>"#;

#[test]
fn stationxml_hand_made_cases() {
    let s = parse_station_xml(HANDMADE).unwrap();
    assert_eq!(s.len(), 2);
    let hz = &s[0];
    assert_eq!(hz.name, "Café & Bar");
    assert_eq!(
        (hz.lat, hz.lon, hz.elev_m),
        (23.5, 121.0, 100.0),
        "first epoch's coordinates kept"
    );
    assert_eq!(hz.channels.len(), 3, "epochs merged");
    let c = &hz.channels[0];
    assert_eq!(c.end, Some(from_ymdhms(2021, 1, 1, 0, 0, 0.0)));
    assert_eq!(c.units, ResponseUnits::Acceleration);
    let p = c.paz.as_ref().unwrap();
    assert!(p.hertz, "digital stage skipped, first LAPLACE used");
    assert_eq!((p.normalization, p.normalization_freq), (1.5, 1.0));
    assert!(p.zeros.is_empty());
    assert_eq!(p.poles.len(), 2);
    assert_eq!((p.poles[1].re, p.poles[1].im), (-0.5, -0.25));
    assert_eq!((p.sensitivity, p.sensitivity_freq), (4e8, 1.0));
    assert_eq!(p.input_units, ResponseUnits::Acceleration);
    let hhn = &hz.channels[1];
    assert_eq!((hhn.loc.as_str(), hhn.rate), ("00", 100.0));
    assert!(hhn.paz.is_none() && hhn.sensitivity.is_none());
    assert_eq!(hz.channels[2].rate, 200.0);
    let active = hz
        .channel(
            &Nslc::new("XX", "HZ", "", "HHZ"),
            Some(from_ymdhms(2022, 1, 1, 0, 0, 0.0)),
        )
        .unwrap();
    assert_eq!(active.rate, 200.0);
    assert_eq!(s[1].id.sta, "EMPTY");
}

#[test]
fn stationxml_malformed() {
    for bad in [
        "",
        "not xml at all",
        "<html><body>Error 500</body></html>",
        "<FDSNStationXML><Network code=\"X\"><Station code=\"A\"></Network></FDSNStationXML>",
        "<FDSNStationXML><Network code=\"X\">",
        "<FDSNStationXML><Network code=\"X\"><Station code=\"A\"><Latitude>north</Latitude></Station></Network></FDSNStationXML>",
        "<FDSNStationXML><Network code=\"X\"><Station code=\"A\"><Channel code=\"B\" startDate=\"soon\"/></Station></Network></FDSNStationXML>",
        "<FDSNStationXML><Network code=\"X\"><Station code=\"A\"><Site><Name>&bogus;</Name></Site></Station></Network></FDSNStationXML>",
        "<FDSNStationXML attr=\"unterminated></FDSNStationXML>",
    ] {
        assert!(
            matches!(parse_station_xml(bad), Err(FdsnError::Xml(_))),
            "{bad:?}"
        );
    }
    assert_eq!(parse_station_xml("<FDSNStationXML/>").unwrap(), vec![]);
}

#[test]
fn usgs_event_text() {
    let e = parse_event_text(&fixture_str("fdsn/usgs_events.txt")).unwrap();
    assert_eq!(e.len(), 6);
    let h = e.iter().find(|e| e.id == "us7000m9g4").unwrap();
    assert_eq!(h.time, from_ymdhms(2024, 4, 2, 23, 58, 12.173));
    assert_eq!((h.lat, h.lon, h.depth_km), (23.8356, 121.5976, 40.0));
    assert_eq!((h.mag_type.as_str(), h.magnitude), ("mww", Some(7.4)));
    assert_eq!(h.location_name, "15 km S of Hualien City, Taiwan");
    assert_eq!(
        (
            h.author.as_str(),
            h.catalog.as_str(),
            h.contributor.as_str()
        ),
        ("us", "us", "us")
    );
    assert_eq!(
        (h.contributor_id.as_str(), h.mag_author.as_str()),
        ("us7000m9g4", "us")
    );
    assert_eq!(e[0].location_name, "2024 Noto Peninsula, Japan Earthquake");
    assert!(
        e.windows(2).all(|w| w[0].time < w[1].time),
        "time-asc order kept"
    );
}
