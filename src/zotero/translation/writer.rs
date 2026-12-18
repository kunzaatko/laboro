//! The writes of the translation operations, as raw item JSON, through the operation's selected
//! write service (`design.md` D1 of `local-first-writes`).
//!
//! The service is selected once per operation, right before its first write, and every write of the
//! operation goes to the same API: versions of the local and the web API are unrelated, so an
//! item's version is always read from the API that will be written ([`Writer::item`]).

use serde_json::{Value, json};

use super::operation::OperationError;
use super::pdf::PdfVersion;
use crate::zotero::contracts::{WriteError, WriteResult};
use crate::zotero::driver::{SelectedWriteService, ZoteroDriver};
use crate::zotero::generated::zotero_web::types;

/// The write service of one translation operation.
pub(crate) struct Writer<'a>(SelectedWriteService<'a>);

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
    /// Selects the operation's write service ([`ZoteroDriver::write_service`]): the local API when
    /// it can write and Laboro may use it, else the web API (with a note when a local API runs but
    /// cannot write). A denied or failed prompt is an error, and so is the lack of both.
    pub(crate) async fn select(zotero: &'a ZoteroDriver) -> Result<(Self, Option<String>), OperationError> {
        let selected = zotero.write_service().await?;
        let note = selected.note().map(str::to_owned);
        Ok((Self(selected), note))
    }

    /// `local-api` or `web-api`.
    pub(crate) fn source(&self) -> &'static str {
        self.0.source_label()
    }

    /// The library this writer writes to, for messages (`web-api library users/12345`).
    pub(crate) fn library(&self) -> String {
        self.0.library()
    }

    /// Creates 1 to 50 items from their JSON in one request; one result per item, in order.
    pub(crate) async fn create_items(
        &self,
        items: &[Value],
    ) -> Result<Vec<Result<WriteResult, WriteError>>, WriteError> {
        let items = items.iter().map(item_data).collect::<Result<Vec<_>, _>>()?;
        self.0.create_items(items, None).await
    }

    /// Patches the given fields of `key` if it is still at `version`.
    pub(crate) async fn patch_item(&self, key: &str, version: i64, fields: &Value) -> Result<WriteResult, WriteError> {
        let patch: types::ItemPatch = serde_json::from_value(fields.clone())
            .map_err(|error| WriteError::Config(format!("invalid item patch: {error}")))?;
        self.0.patch_item(key, version, patch).await
    }

    /// The item's version and data as this API has them (`None`: it is gone).
    pub(crate) async fn item(&self, key: &str) -> Result<Option<(i64, Value)>, WriteError> {
        let item = self.0.get_item(key).await.map_err(|error| WriteError::from(error.0));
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
        let created = self.0.create_attachment(item_data(&attachment)?).await?;
        let key = created.item_key.clone();
        let uploaded = self.0.upload_new_file(&key, pdf.file_name, pdf.bytes).await;
        if let Err(error) = uploaded {
            let removed = self.0.delete_item(&key, created.new_version).await;
            if let Err(cleanup) = removed {
                tracing::warn!(attachment = %key, error = %cleanup, "a fileless attachment could not be deleted");
            }
            return Err(error);
        }
        Ok(key)
    }
}
