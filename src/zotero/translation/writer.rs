//! Where the translation operations write (`design.md` D12): the local API when Zotero runs with a
//! local write API and Laboro may use it, else the web API.
//!
//! The choice is made once per operation, right before its first write, and every write of the
//! operation goes to the same API: versions of the local and the web API are unrelated, so an
//! item's version is always read from the API that will be written. The web API takes the writes
//! only when the local API is not there or cannot write; a denied prompt ends the operation.

use serde_json::{Value, json};

use super::operation::OperationError;
use super::pdf::PdfVersion;
use crate::zotero::contracts::{ReadError, WriteError, WriteResult};
use crate::zotero::driver::{RemoteClient, ZoteroDriver};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::local_write::{LocalWriteError, LocalWriter};
use crate::zotero::service::ZoteroService;

pub(crate) enum Writer<'a> {
    Local(Box<LocalWriter>),
    Web(&'a ZoteroService<RemoteClient>),
}

/// A PDF to store as a child attachment.
pub(crate) struct PdfFile<'a> {
    pub(crate) parent: &'a str,
    pub(crate) url: &'a str,
    pub(crate) version: PdfVersion,
    pub(crate) file_name: &'a str,
    pub(crate) bytes: &'a [u8],
}

/// Item JSON as the generated create type (which keeps every field).
fn item_data(item: &Value) -> Result<types::ItemData, WriteError> {
    serde_json::from_value(item.clone()).map_err(|error| WriteError::Config(format!("invalid item: {error}")))
}

impl<'a> Writer<'a> {
    /// The local writer when it opens; the web API when the local API is not there or cannot
    /// write (with a warning when it runs but cannot write). A denied or failed prompt is an error,
    /// and so is the lack of both.
    pub(crate) async fn select(zotero: &'a ZoteroDriver) -> Result<(Self, Option<String>), OperationError> {
        let reason = match zotero.local_writer().await {
            Ok(local) => return Ok((Self::Local(Box::new(local)), None)),
            Err(reason) if reason.allows_web_fallback() => reason,
            Err(reason) => return Err(OperationError::LocalWrites(reason)),
        };
        match zotero.write_service() {
            Ok(web) => {
                let note = match reason {
                    LocalWriteError::NotEnabled | LocalWriteError::NoLocalApi => None,
                    other => Some(format!("writing through the web API: {other}")),
                };
                Ok((Self::Web(web.service()), note))
            }
            Err(driver) => Err(OperationError::NoWriter {
                driver,
                local: reason.to_string(),
            }),
        }
    }

    /// `local-api` or `web-api`.
    pub(crate) fn source(&self) -> &'static str {
        match self {
            Self::Local(_) => "local-api",
            Self::Web(_) => "web-api",
        }
    }

    /// The library this writer writes to, for messages (`web-api library users/12345`).
    pub(crate) fn library(&self) -> String {
        let (library_type, library_id) = match self {
            Self::Local(local) => local.library(),
            Self::Web(web) => (web.library_type, web.library_id),
        };
        format!("{} library {library_type}/{library_id}", self.source())
    }

    /// Creates 1 to 50 items from their JSON in one request; one result per item, in order.
    pub(crate) async fn create_items(
        &self,
        items: &[Value],
    ) -> Result<Vec<Result<WriteResult, WriteError>>, WriteError> {
        let items = items.iter().map(item_data).collect::<Result<Vec<_>, _>>()?;
        match self {
            Self::Local(local) => {
                local
                    .run(|service| {
                        let items = items.clone();
                        async move { service.create_items(items, None).await }
                    })
                    .await
            }
            Self::Web(web) => web.create_items(items, None).await,
        }
    }

    /// Patches the given fields of `key` if it is still at `version`.
    pub(crate) async fn patch_item(&self, key: &str, version: i64, fields: &Value) -> Result<WriteResult, WriteError> {
        let patch: types::ItemPatch = serde_json::from_value(fields.clone())
            .map_err(|error| WriteError::Config(format!("invalid item patch: {error}")))?;
        match self {
            Self::Local(local) => {
                local
                    .run(|service| {
                        let patch = patch.clone();
                        async move { service.patch_item(key, version, patch).await }
                    })
                    .await
            }
            Self::Web(web) => web.patch_item(key, version, patch).await,
        }
    }

    /// The item's version and data as this API has them (`None`: it is gone).
    pub(crate) async fn item(&self, key: &str) -> Result<Option<(i64, Value)>, WriteError> {
        let read = |result: Result<_, ReadError>| result.map_err(|error| WriteError::from(error.0));
        let item = match self {
            Self::Local(local) => local.run(|service| async move { read(service.get_item(key).await) }).await,
            Self::Web(web) => read(web.get_item(key).await),
        };
        match item {
            Ok(item) => {
                let data = serde_json::to_value(&item.data.data)
                    .map_err(|error| WriteError::Config(format!("unreadable item: {error}")))?;
                Ok(Some((item.data.version, data)))
            }
            Err(WriteError::Api {
                status: 404,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Creates an `imported_url` PDF attachment under `pdf.parent` and uploads the file; returns
    /// the attachment key. When the upload fails the new attachment item is deleted again.
    pub(crate) async fn attach_pdf(&self, pdf: &PdfFile<'_>) -> Result<String, WriteError> {
        let attachment = json!({
            "itemType": "attachment",
            "parentItem": pdf.parent,
            "linkMode": "imported_url",
            "title": pdf.version.title(),
            "url": pdf.url,
            "contentType": "application/pdf",
            "filename": pdf.file_name,
            "tags": [],
        });
        let created = self.create_items(std::slice::from_ref(&attachment)).await?;
        let created = created.into_iter().next().unwrap_or_else(|| {
            Err(WriteError::Api {
                status: 200,
                message: "no create result for the attachment".into(),
            })
        })?;
        let key = created.item_key.clone();
        let uploaded = match self {
            Self::Local(local) => {
                let key = key.as_str();
                local.run(|service| async move { service.upload_new_file(key, pdf.file_name, pdf.bytes).await }).await
            }
            Self::Web(web) => web.upload_new_file(&key, pdf.file_name, pdf.bytes).await,
        };
        if let Err(error) = uploaded {
            let removed = match self {
                Self::Local(local) => {
                    let key = key.as_str();
                    let version = created.new_version;
                    local.run(|service| async move { service.delete_item(key, version).await }).await
                }
                Self::Web(web) => web.delete_item(&key, created.new_version).await,
            };
            if let Err(cleanup) = removed {
                tracing::warn!(attachment = %key, error = %cleanup, "a fileless attachment could not be deleted");
            }
            return Err(error);
        }
        Ok(key)
    }
}
