use std::path::PathBuf;

use super::{engines, platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Php,
    Apache,
    Mysql,
    Composer,
    Mkcert,
    Dbx,
    Hurl,
    Nginx,
    Mariadb,
    Redis,
    Memcached,
    Mailpit,
    Node,
    Postgres,
    Mongo,
    Python,
    Bun,
    Deno,
    Go,
    Cloudflared,
    Adminer,
    Caddy,
    Dart,
    Flutter,
    Jdk,
    AndroidTools,
    PlatformTools,
    Frankenphp,
    Roadrunner,
    Rust,
    Zig,
    Uv,
    Pnpm,
}

impl Kind {
    pub const ALL: [Self; 33] = [
        Self::Php,
        Self::Apache,
        Self::Mysql,
        Self::Composer,
        Self::Mkcert,
        Self::Dbx,
        Self::Hurl,
        Self::Nginx,
        Self::Mariadb,
        Self::Redis,
        Self::Memcached,
        Self::Mailpit,
        Self::Node,
        Self::Postgres,
        Self::Mongo,
        Self::Python,
        Self::Bun,
        Self::Deno,
        Self::Go,
        Self::Cloudflared,
        Self::Adminer,
        Self::Caddy,
        Self::Dart,
        Self::Flutter,
        Self::Jdk,
        Self::AndroidTools,
        Self::PlatformTools,
        Self::Frankenphp,
        Self::Roadrunner,
        Self::Rust,
        Self::Zig,
        Self::Uv,
        Self::Pnpm,
    ];

    pub fn slug(self) -> &'static str {
        engines::get(self).slug
    }

    pub fn label(self) -> &'static str {
        engines::get(self).label
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvPaths {
    pub root: PathBuf,
}

impl EnvPaths {
    pub fn new(configured: &str) -> Self {
        let root = if configured.trim().is_empty() {
            platform::default_data_root()
        } else {
            PathBuf::from(configured.trim())
        };
        Self { root }
    }

    pub fn apps(&self, kind: Kind, ver: &str) -> PathBuf {
        self.root.join("apps").join(format!("{}-{}", kind.slug(), ver))
    }

    /// Composer and mkcert are single files, not versioned directories.
    pub fn app_dir(&self, kind: Kind, ver: &str) -> PathBuf {
        if engines::get(kind).versioned {
            self.apps(kind, ver)
        } else {
            self.root.join("apps").join(kind.slug())
        }
    }

    /// `data\<slug>-<ver>`: a database's files belong to the version that wrote them.
    pub fn data_ver(&self, kind: Kind, ver: &str) -> PathBuf {
        self.root.join("data").join(format!("{}-{ver}", kind.slug()))
    }

    /// `data\<slug>`, shared by every version of a kind.
    pub fn data(&self, kind: Kind) -> PathBuf {
        self.root.join("data").join(kind.slug())
    }

    pub fn conf(&self, kind: Kind) -> PathBuf {
        self.root.join("conf").join(kind.slug())
    }

    /// Version indexes, one JSON file per kind.
    pub fn cache(&self, kind: Kind) -> PathBuf {
        self.root.join("cache").join(format!("{}.json", kind.slug()))
    }

    pub fn conf_apache(&self) -> PathBuf {
        self.root.join("conf").join("apache")
    }

    pub fn vhosts(&self) -> PathBuf {
        self.conf_apache().join("vhosts")
    }

    pub fn certs(&self, host: &str) -> PathBuf {
        self.root.join("certs").join(host)
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let paths = EnvPaths::new("D:\\g");
        assert!(paths.apps(Kind::Php, "8.3.32").ends_with(std::path::Path::new("apps").join("php-8.3.32")));
        assert!(paths.data_ver(Kind::Mysql, "8.4.3").ends_with(std::path::Path::new("data").join("mysql-8.4.3")));
    }
}
