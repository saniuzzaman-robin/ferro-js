use std::net::IpAddr;

use maxminddb::{geoip2, Mmap, Reader};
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

#[napi(object)]
pub struct GeoIpOptions {
    /// `openFile` only: memory-map the file instead of reading it into memory, so the OS shares
    /// and lazily pages it. Replace the database by renaming a new file over the old one; never
    /// truncate or rewrite it in place while it is open (default: false).
    pub mmap: Option<bool>,
    /// Language for `countryName` / `cityName` / `name`: `"en"` (default), `"de"`, `"es"`, `"fr"`,
    /// `"ja"`, `"pt-BR"`, `"ru"` or `"zh-CN"`. Falls back to English when a record has no name in
    /// that language.
    pub locale: Option<String>,
}

#[derive(Clone, Copy)]
enum Locale {
    En,
    De,
    Es,
    Fr,
    Ja,
    PtBr,
    Ru,
    ZhCn,
}

impl Locale {
    fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("en") => Ok(Self::En),
            Some("de") => Ok(Self::De),
            Some("es") => Ok(Self::Es),
            Some("fr") => Ok(Self::Fr),
            Some("ja") => Ok(Self::Ja),
            Some("pt-BR") => Ok(Self::PtBr),
            Some("ru") => Ok(Self::Ru),
            Some("zh-CN") => Ok(Self::ZhCn),
            Some(other) => Err(Error::from_reason(format!(
                "Unsupported locale '{other}' (expected 'en', 'de', 'es', 'fr', 'ja', 'pt-BR', 'ru' or 'zh-CN')"
            ))),
        }
    }

    fn pick(self, names: &geoip2::Names<'_>) -> Option<String> {
        let localized = match self {
            Self::En => names.english,
            Self::De => names.german,
            Self::Es => names.spanish,
            Self::Fr => names.french,
            Self::Ja => names.japanese,
            Self::PtBr => names.brazilian_portuguese,
            Self::Ru => names.russian,
            Self::ZhCn => names.simplified_chinese,
        };
        localized.or(names.english).map(ToOwned::to_owned)
    }
}

/// Backing bytes of an open database.
enum Source {
    Owned(Vec<u8>),
    /// The JS `Buffer` itself, kept alive instead of copied.
    Buffer(Buffer),
    Mmap(Mmap),
}

impl AsRef<[u8]> for Source {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Buffer(b) => b.as_ref(),
            Self::Mmap(m) => m,
        }
    }
}

fn parse_ip(ip: &str) -> Result<IpAddr> {
    ip.trim()
        .parse::<IpAddr>()
        .map_err(|e| Error::from_reason(format!("Invalid IP address '{ip}': {e}")))
}

/// Zero-V8-heap MaxMind `.mmdb` reader held in native Rust memory.
#[napi]
pub struct GeoIpReader {
    reader: Reader<Source>,
    locale: Locale,
}

#[napi]
impl GeoIpReader {
    /// Open a MaxMind `.mmdb` file from disk into Rust memory (or memory-mapped with `{ mmap: true }`).
    #[napi(factory, catch_unwind)]
    pub fn open_file(path: String, options: Option<GeoIpOptions>) -> Result<Self> {
        let locale = Locale::parse(options.as_ref().and_then(|o| o.locale.as_deref()))?;
        let mmap = options.as_ref().and_then(|o| o.mmap).unwrap_or(false);
        let source = if mmap {
            let file = std::fs::File::open(&path).map_err(|e| {
                Error::from_reason(format!("Failed to open MMDB file '{path}': {e}"))
            })?;
            // SAFETY: the mapping is read-only; the documented contract (see `GeoIpOptions.mmap`)
            // is that the file is not truncated or rewritten while it is open.
            let map = unsafe { Mmap::map(&file) }.map_err(|e| {
                Error::from_reason(format!("Failed to map MMDB file '{path}': {e}"))
            })?;
            Source::Mmap(map)
        } else {
            let bytes = std::fs::read(&path).map_err(|e| {
                Error::from_reason(format!("Failed to open MMDB file '{path}': {e}"))
            })?;
            Source::Owned(bytes)
        };
        let reader = Reader::from_source(source)
            .map_err(|e| Error::from_reason(format!("Invalid MMDB file '{path}': {e}")))?;
        Ok(Self { reader, locale })
    }

    /// Load a MaxMind `.mmdb` database from a Node `Buffer` without copying it. The reader keeps the
    /// buffer alive; do not modify the buffer afterwards.
    #[napi(factory, catch_unwind)]
    pub fn from_buffer(buffer: Buffer, options: Option<GeoIpOptions>) -> Result<Self> {
        let locale = Locale::parse(options.as_ref().and_then(|o| o.locale.as_deref()))?;
        let reader = Reader::from_source(Source::Buffer(buffer))
            .map_err(|e| Error::from_reason(format!("Invalid MMDB buffer: {e}")))?;
        Ok(Self { reader, locale })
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
            name: self.locale.pick(&country.country.names),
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
            country_name: self.locale.pick(&city.country.names),
            city_name: self.locale.pick(&city.city.names),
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
