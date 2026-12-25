//! CurseForge: the search on Quilt and the projects given by their slug.

use super::*;

/// Quilt also runs Fabric mods: the search has to offer them, as Modrinth's does.
/// `modLoaderTypes` is a list and overrides `modLoaderType`.
#[tokio::test]
async fn a_search_on_quilt_includes_fabric_mods() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(query_param("modLoaderTypes", "[5,4]"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": 42, "slug": "only-fabric", "name": "Only Fabric", "classId": 6}],
            "pagination": {"index": 0, "pageSize": 20, "resultCount": 1, "totalCount": 1}
        })))
        .mount(&env.server)
        .await;
    let page = env
        .content
        .search(&ContentQuery {
            source: Source::CurseForge,
            loader: Some(LoaderKind::Quilt),
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.items[0].id, "42");
}
