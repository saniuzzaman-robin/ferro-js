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

#[napi(object)]
pub struct AsnLookup {
    pub autonomous_system_number: Option<u32>,
    pub autonomous_system_organization: Option<String>,
}

#[napi(object)]
pub struct GeoIpMetadata {
    /// Unix timestamp in seconds when the database was built.
    pub build_epoch: i64,
    pub database_type: String,
    pub ip_version: u16,
    pub node_count: u32,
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
    #[napi(factory, catch_unwind)]
    pub fn open_file(path: String) -> Result<Self> {
        let reader = Reader::open_readfile(&path)
            .map_err(|e| Error::from_reason(format!("Failed to open MMDB file '{path}': {e}")))?;
        Ok(Self { reader })
    }

    /// Load a MaxMind `.mmdb` database from a Node `Buffer`.
    #[napi(factory, catch_unwind)]
    pub fn from_buffer(buffer: Buffer) -> Result<Self> {
        let reader = Reader::from_source(buffer.to_vec())
            .map_err(|e| Error::from_reason(format!("Invalid MMDB buffer: {e}")))?;
        Ok(Self { reader })
    }

    /// Unix timestamp (seconds) when the loaded `.mmdb` database was built.
    #[napi(getter)]
    pub fn build_epoch(&self) -> i64 {
        self.reader.metadata().build_epoch as i64
    }

    /// Full metadata of the loaded `.mmdb` database.
    #[napi(getter)]
    pub fn metadata(&self) -> GeoIpMetadata {
        let meta = self.reader.metadata();
        GeoIpMetadata {
            build_epoch: meta.build_epoch as i64,
            database_type: meta.database_type.clone(),
            ip_version: meta.ip_version,
            node_count: meta.node_count,
        }
    }

    /// Look up country information for an IPv4 or IPv6 address.
    #[napi(catch_unwind)]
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

        Ok(Some(CountryLookup {
            iso_code: country.country.iso_code.map(ToOwned::to_owned),
            name: country.country.names.english.map(ToOwned::to_owned),
            continent_code: country.continent.code.map(ToOwned::to_owned),
            is_in_european_union: country.country.is_in_european_union.unwrap_or(false),
        }))
    }

    /// Look up city & geolocation information for an IPv4 or IPv6 address.
    #[napi(catch_unwind)]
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

    /// Look up ASN information (for GeoLite2-ASN databases).
    #[napi(catch_unwind)]
    pub fn lookup_asn(&self, ip: String) -> Result<Option<AsnLookup>> {
        let addr = parse_ip(&ip)?;
        let result = self
            .reader
            .lookup(addr)
            .map_err(|e| Error::from_reason(format!("MMDB lookup failed: {e}")))?;

        let Some(asn) = result
            .decode::<geoip2::Asn>()
            .map_err(|e| Error::from_reason(format!("MMDB decode failed: {e}")))?
        else {
            return Ok(None);
        };

        Ok(Some(AsnLookup {
            autonomous_system_number: asn.autonomous_system_number,
            autonomous_system_organization: asn
                .autonomous_system_organization
                .map(ToOwned::to_owned),
        }))
    }

    /// Look up the raw decoded MMDB record as JSON (works for Country, City, ASN, or custom MMDBs).
    #[napi(catch_unwind)]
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
