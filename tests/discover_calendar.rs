// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for calendar discovery.
use cfait::client::core::RustyClient;
use cfait::context::TestContext;
use mockito::Server;
use std::sync::Arc;

#[tokio::test]
async fn test_discover_calendar_fast_heuristic_success() {
    let mut server = Server::new_async().await;
    let url = server.url();
    let base_path = "/dav/calendars/user/";

    // Mock the initial PROPFIND to list resources, including one ending in .ics.
    // This should trigger the fast heuristic and stop further discovery.
    let mock_list = server
        .mock("PROPFIND", base_path)
        .with_status(207)
        .with_body(
            r#"
            <d:multistatus xmlns:d="DAV:">
                <d:response>
                    <d:href>/dav/calendars/user/photos/</d:href>
                </d:response>
                <d:response>
                    <d:href>/dav/calendars/user/tasks.ics</d:href>
                </d:response>
            </d:multistatus>
        "#,
        )
        .create_async()
        .await;

    let ctx = Arc::new(TestContext::new());
    let client = RustyClient::new(ctx, &format!("{}{}", url, base_path), "u", "p", false, None)
        .expect("Client creation failed");

    let result = client.discover_calendar().await;

    // The client should return its base path because it found an .ics file within it.
    assert!(
        result.is_ok() && result.as_ref().unwrap() == &base_path.to_string(),
        "Should return base_path on fast heuristic success"
    );

    // Verify only the initial ListResources PROPFIND was made.
    mock_list.assert();
}

#[tokio::test]
async fn test_discover_calendar_full_fallback_success() {
    let mut server = Server::new_async().await;
    let url = server.url();
    let base_path = "/"; // Start discovery from the root

    // 1. Mock the initial PROPFIND to return no .ics files, forcing a fallback.
    let mock_list = server
        .mock("PROPFIND", base_path)
        .with_status(207)
        .with_body(
            r#"
            <d:multistatus xmlns:d="DAV:">
                <d:response>
                    <d:href>/some-other-folder/</d:href>
                </d:response>
            </d:multistatus>
        "#,
        )
        .create_async()
        .await;

    // 2. Mock the current-user-principal discovery.
    let principal_path = "/principals/users/testuser/";
    let mock_principal = server
        .mock("PROPFIND", base_path)
        .match_body(mockito::Matcher::Regex(
            "current-user-principal".to_string(),
        ))
        .with_status(207)
        .with_body(format!(
            r#"
            <d:multistatus xmlns:d="DAV:">
                <d:response>
                    <d:href>/</d:href>
                    <d:propstat>
                        <d:prop>
                            <d:current-user-principal>
                                <d:href>{}</d:href>
                            </d:current-user-principal>
                        </d:prop>
                        <d:status>HTTP/1.1 200 OK</d:status>
                    </d:propstat>
                </d:response>
            </d:multistatus>
        "#,
            principal_path
        ))
        .create_async()
        .await;

    // 3. Mock the calendar-home-set discovery.
    let home_set_path = "/calendars/testuser/";
    let mock_home_set = server
        .mock("PROPFIND", principal_path)
        .match_body(mockito::Matcher::Regex("calendar-home-set".to_string()))
        .with_status(207)
        .with_body(format!(
            r#"
            <d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
                <d:response>
                    <d:href>{}</d:href>
                    <d:propstat>
                        <d:prop>
                            <c:calendar-home-set>
                                <d:href>{}</d:href>
                            </c:calendar-home-set>
                        </d:prop>
                        <d:status>HTTP/1.1 200 OK</d:status>
                    </d:propstat>
                </d:response>
            </d:multistatus>
        "#,
            principal_path, home_set_path
        ))
        .create_async()
        .await;

    // 4. Mock the final calendar discovery.
    let primary_calendar_path = "/calendars/testuser/primary/";
    let mock_calendars = server
        .mock("PROPFIND", home_set_path)
        .match_body(mockito::Matcher::Regex("resourcetype".to_string()))
        .with_status(207)
        .with_body(format!(
            r#"
            <d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
                <d:response>
                    <d:href>{}</d:href>
                    <d:propstat>
                        <d:prop>
                            <d:resourcetype><c:calendar/></d:resourcetype>
                        </d:prop>
                        <d:status>HTTP/1.1 200 OK</d:status>
                    </d:propstat>
                </d:response>
            </d:multistatus>
        "#,
            primary_calendar_path
        ))
        .create_async()
        .await;

    let ctx = Arc::new(TestContext::new());
    let client = RustyClient::new(ctx, &format!("{}{}", url, base_path), "u", "p", false, None)
        .expect("Client creation failed");

    let result = client.discover_calendar().await;

    // The client should return the path of the first calendar it found in the home-set.
    assert!(
        result.is_ok() && result.as_ref().unwrap() == &primary_calendar_path.to_string(),
        "Should return the discovered calendar path on fallback success"
    );

    // Verify the full chain of discovery requests was made.
    mock_list.assert();
    mock_principal.assert();
    mock_home_set.assert();
    mock_calendars.assert();
}

// Helper: mock a single-collection PROPFIND response carrying the given
// supported-calendar-component-set and current-user-privilege-set bodies,
// then return what get_supported_components() parsed out of it. Shared by the
// privilege tests below to avoid repeating the mock-and-parse setup three times.
async fn supported_components_for(privilege_set: &str, component_set: &str) -> (Vec<String>, bool) {
    let mut server = Server::new_async().await;
    let url = server.url();
    let cal_path = "/dav/calendars/user/tasks/";

    let body = format!(
        r#"
        <d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
            <d:response>
                <d:href>{}</d:href>
                <d:propstat>
                    <d:prop>
                        {}
                        {}
                    </d:prop>
                    <d:status>HTTP/1.1 200 OK</d:status>
                </d:propstat>
            </d:response>
        </d:multistatus>
    "#,
        cal_path, component_set, privilege_set
    );

    let mock = server
        .mock("PROPFIND", cal_path)
        .with_status(207)
        .with_body(body)
        .create_async()
        .await;

    let ctx = Arc::new(TestContext::new());
    let client = RustyClient::new(ctx, &format!("{}{}", url, cal_path), "u", "p", false, None)
        .expect("Client creation failed");

    let result = client
        .get_supported_components(cal_path)
        .await
        .expect("get_supported_components failed");

    // Verify the PROPFIND request was actually made.
    mock.assert();

    result
}

const VTODO_COMPONENT_SET: &str = r#"
    <c:supported-calendar-component-set>
        <c:comp name="VEVENT"/>
        <c:comp name="VTODO"/>
    </c:supported-calendar-component-set>"#;

// Regression test: servers such as Xandikos advertise write access via the
// DAV:all aggregate privilege (RFC 3744 section 3.13) rather than an explicit
// <write/> element. Such collections must be treated as writable, otherwise
// they are dropped from discovery and no remote task lists appear.
#[tokio::test]
async fn test_supported_components_dav_all_is_writable() {
    let privilege_set = r#"
        <d:current-user-privilege-set>
            <d:privilege><d:all/></d:privilege>
        </d:current-user-privilege-set>"#;

    let (components, can_write) =
        supported_components_for(privilege_set, VTODO_COMPONENT_SET).await;

    assert!(
        can_write,
        "DAV:all aggregate privilege must be treated as writable"
    );
    assert!(
        components.iter().any(|c| c == "VTODO"),
        "VTODO component should be parsed from the component set"
    );
}

// A privilege set that grants only read access must keep can_write false so
// genuinely read-only collections are still filtered out of discovery.
#[tokio::test]
async fn test_supported_components_read_only_is_not_writable() {
    let privilege_set = r#"
        <d:current-user-privilege-set>
            <d:privilege><d:read/></d:privilege>
        </d:current-user-privilege-set>"#;

    let (_components, can_write) =
        supported_components_for(privilege_set, VTODO_COMPONENT_SET).await;

    assert!(
        !can_write,
        "a read-only privilege set must not be treated as writable"
    );
}

// When the server advertises no current-user-privilege-set at all, the client
// assumes the collection is writable rather than hiding it.
#[tokio::test]
async fn test_supported_components_absent_privilege_set_defaults_writable() {
    let (_components, can_write) = supported_components_for("", VTODO_COMPONENT_SET).await;

    assert!(
        can_write,
        "an absent privilege set should default to writable"
    );
}

// --- Nextcloud-style 405 regression tests -------------------------------
// Nextcloud deliberately answers 405 to DAV methods on its web root `/`
// (lib/OC.php: "not allowed any more to prevent people mounting this root
// directly"). libdav's find_current_user_principal falls back to querying
// `/` when the configured base URL does not expose current-user-principal,
// turning that 405 into a hard "offline mode" error. The client must instead
// walk up from the configured base path (and finally try /.well-known/caldav)
// without ever treating the root 405 as fatal.

/// Multistatus body for a PROPFIND that does NOT contain the requested
/// property (404 propstat, no href) — as a calendar collection answers a
/// current-user-principal query.
fn propfind_empty_body(href: &str) -> String {
    format!(
        r#"<d:multistatus xmlns:d="DAV:">
            <d:response>
                <d:href>{href}</d:href>
                <d:propstat>
                    <d:prop/>
                    <d:status>HTTP/1.1 404 Not Found</d:status>
                </d:propstat>
            </d:response>
        </d:multistatus>"#
    )
}

/// Multistatus body carrying a current-user-principal href.
fn propfind_principal_body(resource_href: &str, principal_href: &str) -> String {
    format!(
        r#"<d:multistatus xmlns:d="DAV:">
            <d:response>
                <d:href>{resource_href}</d:href>
                <d:propstat>
                    <d:prop>
                        <d:current-user-principal>
                            <d:href>{principal_href}</d:href>
                        </d:current-user-principal>
                    </d:prop>
                    <d:status>HTTP/1.1 200 OK</d:status>
                </d:propstat>
            </d:response>
        </d:multistatus>"#
    )
}

/// Multistatus body carrying a calendar-home-set href.
fn propfind_home_set_body(resource_href: &str, home_set_href: &str) -> String {
    format!(
        r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
            <d:response>
                <d:href>{resource_href}</d:href>
                <d:propstat>
                    <d:prop>
                        <c:calendar-home-set>
                            <d:href>{home_set_href}</d:href>
                        </c:calendar-home-set>
                    </d:prop>
                    <d:status>HTTP/1.1 200 OK</d:status>
                </d:propstat>
            </d:response>
        </d:multistatus>"#
    )
}

/// Multistatus body for a Depth:1 listing containing one writable VTODO
/// calendar collection.
fn propfind_calendar_list_body(home_set_href: &str, calendar_href: &str) -> String {
    format!(
        r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
            <d:response>
                <d:href>{home_set_href}</d:href>
                <d:propstat>
                    <d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop>
                    <d:status>HTTP/1.1 200 OK</d:status>
                </d:propstat>
            </d:response>
            <d:response>
                <d:href>{calendar_href}</d:href>
                <d:propstat>
                    <d:prop>
                        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
                        <d:displayname>Personal</d:displayname>
                        <c:supported-calendar-component-set>
                            <c:comp name="VTODO"/>
                            <c:comp name="VEVENT"/>
                        </c:supported-calendar-component-set>
                    </d:prop>
                    <d:status>HTTP/1.1 200 OK</d:status>
                </d:propstat>
            </d:response>
        </d:multistatus>"#
    )
}

fn principal_query() -> mockito::Matcher {
    mockito::Matcher::Regex("current-user-principal".to_string())
}

// Regression for https://git.disroot.org/trougnouf/cfait/issues/35
// The user pasted a calendar-collection URL (…/remote.php/dav/calendars/u/personal/).
// The base path has no current-user-principal, and the web root answers 405;
// discovery must walk up to /remote.php/dav/ and still succeed.
#[tokio::test]
async fn test_get_calendars_walks_up_past_405_root() {
    let mut server = Server::new_async().await;
    let url = server.url();
    let principal_path = "/remote.php/dav/principals/users/user/";
    let home_set_path = "/remote.php/dav/calendars/user/";
    let calendar_path = "/remote.php/dav/calendars/user/personal/";
    let base_path = calendar_path; // configured URL is the collection itself

    // Deeper ancestors answer 207 without the principal property.
    for path in [
        "/remote.php/dav/calendars/user/personal/",
        "/remote.php/dav/calendars/user/",
        "/remote.php/dav/calendars/",
    ] {
        server
            .mock("PROPFIND", path)
            .match_body(principal_query())
            .with_status(207)
            .with_body(propfind_empty_body(path))
            .create_async()
            .await;
    }
    // The DAV root exposes the principal.
    server
        .mock("PROPFIND", "/remote.php/dav/")
        .match_body(principal_query())
        .with_status(207)
        .with_body(propfind_principal_body("/remote.php/dav/", principal_path))
        .create_async()
        .await;
    // The web root must never be treated as a fatal error (Nextcloud: 405).
    let root_405 = server
        .mock("PROPFIND", "/")
        .match_body(principal_query())
        .with_status(405)
        .expect(0)
        .create_async()
        .await;
    // Home-set discovery on the principal.
    server
        .mock("PROPFIND", principal_path)
        .match_body(mockito::Matcher::Regex("calendar-home-set".to_string()))
        .with_status(207)
        .with_body(propfind_home_set_body(principal_path, home_set_path))
        .create_async()
        .await;
    // Depth:1 listing of the home set.
    server
        .mock("PROPFIND", home_set_path)
        .match_body(mockito::Matcher::Regex("resourcetype".to_string()))
        .with_status(207)
        .with_body(propfind_calendar_list_body(home_set_path, calendar_path))
        .create_async()
        .await;

    let ctx = Arc::new(TestContext::new());
    let client = RustyClient::new(ctx, &format!("{url}{base_path}"), "u", "p", false, None)
        .expect("Client creation failed");

    let calendars = client
        .get_calendars()
        .await
        .expect("discovery must succeed despite the 405 web root");

    assert!(
        calendars.iter().any(|c| c.href == calendar_path),
        "expected the personal calendar in {:?}",
        calendars.iter().map(|c| &c.href).collect::<Vec<_>>()
    );
    root_405.assert();
}

// Same issue, but the configured URL is the bare server root: the only
// discovery avenue left is the RFC 6764 well-known URI, whose redirect
// (e.g. Nextcloud's 301 to /remote.php/dav/) must be followed.
#[tokio::test]
async fn test_get_calendars_well_known_fallback_after_405() {
    let mut server = Server::new_async().await;
    let url = server.url();
    let principal_path = "/remote.php/dav/principals/users/user/";
    let home_set_path = "/remote.php/dav/calendars/user/";
    let calendar_path = "/remote.php/dav/calendars/user/personal/";

    // Web root rejects DAV methods, as Nextcloud does.
    server
        .mock("PROPFIND", "/")
        .match_body(principal_query())
        .with_status(405)
        .create_async()
        .await;
    // /.well-known/caldav redirects to the DAV root (same origin).
    server
        .mock("PROPFIND", "/.well-known/caldav")
        .match_body(principal_query())
        .with_status(301)
        .with_header("Location", &format!("{url}/remote.php/dav/"))
        .create_async()
        .await;
    server
        .mock("PROPFIND", "/remote.php/dav/")
        .match_body(principal_query())
        .with_status(207)
        .with_body(propfind_principal_body("/remote.php/dav/", principal_path))
        .create_async()
        .await;
    server
        .mock("PROPFIND", principal_path)
        .match_body(mockito::Matcher::Regex("calendar-home-set".to_string()))
        .with_status(207)
        .with_body(propfind_home_set_body(principal_path, home_set_path))
        .create_async()
        .await;
    server
        .mock("PROPFIND", home_set_path)
        .match_body(mockito::Matcher::Regex("resourcetype".to_string()))
        .with_status(207)
        .with_body(propfind_calendar_list_body(home_set_path, calendar_path))
        .create_async()
        .await;

    let ctx = Arc::new(TestContext::new());
    let client =
        RustyClient::new(ctx, &url, "u", "p", false, None).expect("Client creation failed");

    let calendars = client
        .get_calendars()
        .await
        .expect("discovery must succeed via the well-known redirect");

    assert!(
        calendars.iter().any(|c| c.href == calendar_path),
        "expected the personal calendar in {:?}",
        calendars.iter().map(|c| &c.href).collect::<Vec<_>>()
    );
}
