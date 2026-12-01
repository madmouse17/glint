use std::path::PathBuf;

use super::platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Php,
    Apache,
    Mysql,
    Composer,
    Mkcert,
}

impl Kind {
    pub const ALL: [Self; 5] = [Self::Php, Self::Apache, Self::Mysql, Self::Composer, Self::Mkcert];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Php => "php",
            Self::Apache => "apache",
            Self::Mysql => "mysql",
            Self::Composer => "composer",
            Self::Mkcert => "mkcert",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Php => "PHP",
            Self::Apache => "Apache",
            Self::Mysql => "MySQL",
            Self::Composer => "Composer",
            Self::Mkcert => "mkcert",
        }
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
        match kind {
            Kind::Composer | Kind::Mkcert => self.root.join("apps").join(kind.slug()),
            _ => self.apps(kind, ver),
        }
    }

    pub fn data_mysql(&self, ver: &str) -> PathBuf {
        self.root.join("data").join(format!("mysql-{ver}"))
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
        assert!(paths.apps(Kind::Php, "8.3.32").ends_with("apps\\php-8.3.32"));
        assert!(paths.data_mysql("8.4.3").ends_with("data\\mysql-8.4.3"));
    }
}
