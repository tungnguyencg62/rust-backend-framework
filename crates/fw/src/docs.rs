//! OpenAPI document and Swagger UI (feature `openapi`).

use axum::Router;
use fw_kernel::error::{ErrorBody, ErrorDetail, FieldError};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::openapi::{ComponentsBuilder, InfoBuilder, OpenApi, OpenApiBuilder};
use utoipa_swagger_ui::SwaggerUi;

use crate::Module;

/// Name of the bearer-token security scheme. Handlers that need a token
/// reference it with `security(("bearer_auth" = []))`.
pub const BEARER_AUTH: &str = "bearer_auth";

pub fn build(
    name: &str,
    version: &str,
    modules: &[Box<dyn Module>],
    realtime: bool,
    push: bool,
) -> OpenApi {
    let components = ComponentsBuilder::new()
        .security_scheme(
            BEARER_AUTH,
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        )
        .schema_from::<ErrorBody>()
        .schema_from::<ErrorDetail>()
        .schema_from::<FieldError>()
        .build();

    let mut doc = OpenApiBuilder::new()
        .info(InfoBuilder::new().title(name).version(version).build())
        .components(Some(components))
        .build();
    doc.merge(fw_auth::routes::openapi());
    doc.merge(crate::account::openapi());
    doc.merge(fw_rbac::routes::openapi());
    if realtime {
        doc.merge(fw_realtime::routes::openapi());
    }
    if push {
        doc.merge(fw_push::routes::openapi());
    }

    for module in modules {
        if let Some(module_doc) = module.openapi() {
            doc.merge(module_doc);
        }
    }
    doc
}

/// Serves the document at `/openapi.json` and Swagger UI at `/docs`.
pub fn router(doc: OpenApi) -> Router {
    SwaggerUi::new("/docs").url("/openapi.json", doc).into()
}
