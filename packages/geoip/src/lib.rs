use std::net::IpAddr;

use maxminddb::{geoip2, Reader};
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct CountryLookup {
    pub iso_code: Option<String>,
    pub name: Option<String>,
    pub continent_code: Option<String>,
    pub is_in_european_union: bool,
}

#[napi(object)]
pub struct CityLookup {
    pub country_iso_code: Option<String>,
    pub country_name: Option<String>,
    pub city_name: Option<String>,
    pub postal_code: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub time_zone: Option<String>,
}

fn parse_ip(ip: &str) -> Result<IpAddr> {
    ip.trim()
        .parse::<IpAddr>()
        .map_err(|e| Error::from_reason(format!("Invalid IP address '{ip}': {e}")))
}

/// Zero-V8-heap MaxMind `.mmdb` reader held in native Rust memory.
#[napi]
pub struct GeoIpReader {
    reader: Reader<Vec<u8>>,
}

#[napi]
impl GeoIpReader {
    /// Open a MaxMind `.mmdb` file from disk into Rust memory.
    #[napi(factory)]
    pub fn open_file(path: String) -> Result<Self> {
        let reader = Reader::open_readfile(&path)
            .map_err(|e| Error::from_reason(format!("Failed to open MMDB file '{path}': {e}")))?;
        Ok(Self { reader })
    }

    /// Load a MaxMind `.mmdb` database from a Node `Buffer`.
    #[napi(factory)]
    pub fn from_buffer(buffer: Buffer) -> Result<Self> {
        let reader = Reader::from_source(buffer.to_vec())
            .map_err(|e| Error::from_reason(format!("Invalid MMDB buffer: {e}")))?;
        Ok(Self { reader })
    }

    /// Look up country information for an IPv4 or IPv6 address.
    #[napi]
    pub fn lookup_country(&self, ip: String) -> Result<Option<CountryLookup>> {
        let addr = parse_ip(&ip)?;
        let result = self
            .reader
            .lookup(addr)
            .map_err(|e| Error::from_reason(format!("MMDB lookup failed: {e}")))?;

        let Some(country) = result
            .decode::<geoip2::Country>()
            .map_err(|e| Error::from_reason(format!("MMDB decode failed: {e}")))?
        else {
            return Ok(None);
        };

        let iso_code = country.country.iso_code.map(ToOwned::to_owned);
        let name = country.country.names.english.map(ToOwned::to_owned);
        let continent_code = country.continent.code.map(ToOwned::to_owned);
        let is_in_european_union = country.country.is_in_european_union.unwrap_or(false);

        Ok(Some(CountryLookup {
            iso_code,
            name,
            continent_code,
            is_in_european_union,
        }))
    }

    /// Look up city & geolocation information for an IPv4 or IPv6 address.
    #[napi]
    pub fn lookup_city(&self, ip: String) -> Result<Option<CityLookup>> {
        let addr = parse_ip(&ip)?;
        let result = self
            .reader
            .lookup(addr)
            .map_err(|e| Error::from_reason(format!("MMDB lookup failed: {e}")))?;

        let Some(city) = result
            .decode::<geoip2::City>()
            .map_err(|e| Error::from_reason(format!("MMDB decode failed: {e}")))?
        else {
            return Ok(None);
        };

        Ok(Some(CityLookup {
            country_iso_code: city.country.iso_code.map(ToOwned::to_owned),
            country_name: city.country.names.english.map(ToOwned::to_owned),
            city_name: city.city.names.english.map(ToOwned::to_owned),
            postal_code: city.postal.code.map(ToOwned::to_owned),
            latitude: city.location.latitude,
            longitude: city.location.longitude,
            time_zone: city.location.time_zone.map(ToOwned::to_owned),
        }))
    }

    /// Look up the raw decoded MMDB record as JSON (works for Country, City, ASN, or custom MMDBs).
    #[napi]
    pub fn lookup_raw(&self, ip: String) -> Result<Option<serde_json::Value>> {
        let addr = parse_ip(&ip)?;
        let result = self
            .reader
            .lookup(addr)
            .map_err(|e| Error::from_reason(format!("MMDB lookup failed: {e}")))?;

        result
            .decode::<serde_json::Value>()
            .map_err(|e| Error::from_reason(format!("MMDB decode failed: {e}")))
    }
}
