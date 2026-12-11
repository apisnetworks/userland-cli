"""A stand-in for the ApisCP API, served by the mock panel socket.  Used
only to test panel-userland-cli.

Settings, read on every call from the environment or, when MOCK_CONF names
a file of NAME=value lines, from that file (so a running mock-panel can be
reconfigured):
  MOCK_SHAPE  grouped | flat | colon | prefixed     shape of misc_list_commands
  MOCK_INFO   bulk | keyed | permodule | single | none
                                                     how misc_command_info behaves: bulk answers
                                                     without a filter and, as the documentation
                                                     shows for "misc:i admin:collect", gives a
                                                     lone match as a bare record; keyed always
                                                     keys records by command; permodule and
                                                     single insist on a filter; none refuses
  MOCK_PARAMS php8 | php7 | source                   how a command's parameters are described

The record misc_command_info returns for a command follows the one printed
in the ApisCP documentation: the docblock, the parameters as PHP's
ReflectionParameter prints them (php8: current PHP; php7: as PHP printed
them up to 8.0, with "Array" for any array default and long strings cut
short), and a signature with optional parameters in nested brackets.
"source" is this mock's earlier guess, kept to exercise the parser: a
signature in PHP source form and parameters as name => description.
"""
import fnmatch, os, re, time


def setting(name, default):
    conf = os.environ.get("MOCK_CONF")
    if conf and os.path.exists(conf):
        with open(conf) as f:
            for line in f:
                key, _, value = line.strip().partition("=")
                if key == name:
                    return value
    return os.environ.get(name, default)

# The panel's message classes: Error_Reporter's E_OK, E_DEBUG, E_DEPRECATED,
# E_INFO, E_WARNING, E_ERROR, E_REPORT, E_FATAL and E_EXCEPTION.
SUCCESS, DEBUG, DEPRECATED, INFO, WARNING, ERROR, REPORT, FATAL, EXCEPTION = 0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80
LABELS = {SUCCESS: "SUCCESS", DEBUG: "DEBUG", DEPRECATED: "DEPRECATED", INFO: "INFO", WARNING: "WARNING",
          ERROR: "ERROR", REPORT: "REPORT", FATAL: "FATAL", EXCEPTION: "EXCEPTION"}

# name -> (signature args, return, doc, {param: doc})
# The mock answers every caller alike, so one table holds the lot: what an
# appliance administrator has ...
ADMIN = {
    "admin_add_site": ("string $domain, string $admin, array $opts = []", "bool", "Create a new site", {"domain": "primary domain", "admin": "admin username", "opts": "service options"}),
    "admin_delete_site": ("?string $site, array $flags = []", "bool", "Delete a site", {"site": "site identifier"}),
    "admin_edit_site": ("string $site, array $opts = []", "bool", "Edit a site", {}),
    "admin_get_domains": ("", "array", "List all domains on the server", {}),
    "admin_collect": ("?array $params = [], array $query = null, array $sites = []", "array", "Collect account info", {}),
    "admin_locate_webapps": ("$site = null", "array", "Locate webapps under site", {}),
    "admin_activate_site": ("$site", "bool", "Activate site", {}),
    "admin_deactivate_site": ("$site, array $flags = []", "bool", "Deactivate site", {}),
    "admin_kill_site": ("string $site", "bool", "Terminate all processes of a site", {"site": "site identifier"}),
    "scope_list": ("", "array", "List all scopes", {}),
    "scope_get": ("string $name, ...$val", "mixed", "Get scope value", {"name": "scope name"}),
    "scope_set": ("string $name, ...$val", "bool", "Set scope value", {"name": "scope name"}),
    "scope_info": ("string $name", "array", "Get scope information", {}),
    "rampart_is_banned": ("string $ip, string $jail = null", "int", "Check if IP is banned", {}),
    "rampart_unban": ("string $ip = null, string $jail = null", "bool", "Unban an IP address", {}),
    "rampart_whitelist": ("string $ip, string $mode = 'add'", "bool", "Whitelist an IP", {}),
    "dns_add_zone": ("string $domain, string $ip", "bool", "Add DNS zone to service", {}),
}
# ... and what an account has.
SITE = {
    "aliases_add_domain": ("string $domain, string $path", "bool", "Add an addon domain", {"domain": "domain name", "path": "document root"}),
    "aliases_remove_domain": ("string $domain", "bool", "Remove an addon domain", {}),
    "aliases_list_shared_domains": ("", "array", "List addon domains", {}),
    "aliases_synchronize_changes": ("", "bool", "Apply pending domain changes", {}),
    "mysql_list_databases": ("", "array", "List MySQL databases", {}),
    "mysql_list_users": ("", "array", "List MySQL users", {}),
    "mysql_add_user": ("string $user, string $host, string $password, int $maxconn = 10", "bool", "Add a MySQL user", {}),
    "mysql_delete_database": ("string $db", "bool", "Delete a MySQL database", {"db": "database name"}),
    "mysql_set_privileges": ("string $user, string $host, string $db, array $privileges", "bool", "Set grants on a database", {}),
    "file_stat": ("string $file", "array", "Give information about a file", {"file": "path to stat"}),
    "file_chown": ("$mFile, $mUser, $mRecursive = false", "bool", "Change ownership", {}),
    "file_delete": ("$file, bool $recursive = false", "bool", "Delete a file", {}),
    "file_audit": ("string $path, array $requirements = [], bool $union = true", "?array", "Audit path for modified files", {}),
    "file_copy": ("string $source, string $dest, bool $force = true, bool $recursive = true, bool $prune = false, int $depth = 0", "bool", "Copy files and directories", {"source": "file or directory to copy", "dest": "where the copy goes", "depth": "levels of subdirectories to copy"}),
    "wordpress_install": ("string $hostname, string $path = '', array $opts = []", "bool", "Install WordPress into a pre-existing location", {"hostname": "domain or subdomain", "path": "optional path under hostname"}),
    "wordpress_update_all": ("string $hostname, string $path = '', string $version = null", "bool", "Update core, plugins and themes", {}),
    "wordpress_fortify": ("string $hostname, string $path = '', string $mode = 'max', $args = []", "bool", "Restrict write access", {}),
    "letsencrypt_append": ("array|string $names, bool $verifyip = true", "bool", "Append names to the SSL certificate", {}),
    "email_remove_vacation": ("string $user = null", "bool", "Remove vacation auto-responder", {}),
    "user_delete": ("string $user, bool $purge = false", "bool", "Delete a user", {}),
    "site_ip_address": ("", "string", "Get site IP address", {}),
    "web_list_subdomains": ("string $filter = '', $tokens = null", "array", "List subdomains", {}),
}
COMMON = {
    "misc_list_commands": ("string $filter = ''", "array", "Get all available module commands", {"filter": "glob-style filter"}),
    "misc_command_info": ("string $filter = ''", "array", "Get command information", {}),
    "misc_l": ("string $filter = ''", "array", "Wrapper for list_commands", {}),
    "misc_i": ("string $filter = ''", "array", "Wrapper for command_info", {}),
    "misc_cp_version": ("string $field = ''", "array|string", "Get control panel version", {}),
    "common_whoami": ("", "string", "Current username", {}),
    "common_get_service_value": ("string $mSrvcType, string $mSrvcName = null, $default = null", "mixed", "Get a service value", {}),
    "common_load_preferences": ("", "array", "Load user preferences", {}),
    "auth_set_temp_password": ("string $item, int $duration = 120, string $password = null", "string", "Assign a temporary password", {}),
}
# Bulk filler so timings reflect a realistic catalog (~2,000 commands).
FILLER = {}
for m in range(60):
    for f in range(33):
        FILLER["mod%02d_do_thing_%02d" % (m, f)] = ("string $name, int $count = 1, bool $force = false", "bool", "Filler command %d of module %d with a reasonably long description line" % (f, m), {"name": "a name", "count": "how many"})


# Calls that exist only to exercise the client: argument encoding, result
# types, messages and failures.
TEST = {
    "test_echo": ("...$args", "array", "Return the arguments as received", {}),
    "test_named": ("string $a, string $b = '', array $opts = [], ?string $n = null, int $count = 10, float $ratio = 1.5, string $mode = 'max', string $digits = '12', bool $flag = false, $last = 0, $const = self::KEEP, $tail = null", "array", "Return the arguments as received", {"a": "the only required one"}),
    "test_types": ("", "array", "One value of every type", {}),
    "test_scalar": ("string $which", "mixed", "A single scalar", {}),
    "test_warn": ("", "string", "Succeed with non-fatal messages", {}),
    "test_fail": ("", "bool", "Fail with two errors and a warning", {}),
    "test_fail_bare": ("", "bool", "Fail without saying why", {}),
    "test_messages": ("", "string", "Succeed with a message of every class that is not an error", {}),
    "test_report": ("", "bool", "Fail with nothing but a report", {}),
    "test_fatal": ("", "bool", "Fail with an error and a fatal error", {}),
    "test_exception": ("", "bool", "Fail after a success message, with an exception and a report", {}),
    "test_odd": ("", "string", "Succeed, with a message of no known class", {}),
    "test_sleep": ("float $seconds", "bool", "Answer late", {}),
}


def commands():
    """Every command the mock has."""
    table = dict(COMMON)
    table.update(FILLER)
    table.update(TEST)
    table.update(ADMIN)
    table.update(SITE)
    return table


def _matches(name, flt):
    if not flt:
        return True
    mod, fn = name.split("_", 1)
    return fnmatch.fnmatch(name, flt) or fnmatch.fnmatch("%s:%s" % (mod, fn.replace("_", "-")), flt)


def _declarations(args_):
    """Split "string $a, array $b = ['x', 'y']" into (type, dots, name, default)."""
    parts, depth, quote, cur = [], 0, None, ""
    for ch in args_:
        if quote:
            quote = None if ch == quote else quote
        elif ch in "'\"":
            quote = ch
        elif ch in "[(":
            depth += 1
        elif ch in "])":
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(cur); cur = ""; continue
        cur += ch
    parts.append(cur)
    out = []
    for part in (p.strip() for p in parts):
        if part:
            m = re.match(r"^(?P<type>[^$.]*?)\s*(?P<dots>\.\.\.)?\$(?P<name>\w+)(?:\s*=\s*(?P<default>.+))?$", part)
            out.append((m.group("type"), bool(m.group("dots")), m.group("name"), m.group("default")))
    return out


def _reflected(index, decl, php7):
    """One parameter as ReflectionParameter::__toString() prints it."""
    type_, dots, name, default = decl
    optional = dots or default is not None
    if default == "null":
        default = "NULL"
        if type_ and not type_.startswith("?") and "|" not in type_:
            type_ = "?" + type_          # "string $x = null" is implicitly nullable
    if php7:
        if type_.startswith("?"):
            type_ = type_[1:] + " or NULL"
        if default is not None and (default.startswith("[") or default.startswith("array")):
            default = "Array"
        elif default is not None and default.startswith("'") and len(default) > 17:
            default = default[:16] + "...'"
    text = "Parameter #%d [ <%s> " % (index, "optional" if optional else "required")
    text += (type_ + " " if type_ else "") + ("..." if dots else "") + "$" + name
    if default is not None:
        text += " = " + default
    return text + " ]"


def _bracketed(name, decls):
    """The signature the way the panel writes it: name(type $a,[type $b,[type $c]])."""
    text, open_ = "", 0
    for i, (type_, dots, pname, default) in enumerate(decls):
        one = (type_.lstrip("?") + " " if type_ else "") + ("..." if dots else "") + "$" + pname
        if dots or default is not None:
            text += ("," if i else "") + "[" + one
            open_ += 1
        else:
            text += ("," if i else "") + one
    return "%s(%s%s)" % (name, text, "]" * open_)


def _info(table, name):
    args_, ret, doc, pdoc = table[name]
    decls = _declarations(args_)
    req = len([d for d in decls if not d[1] and d[3] is None])
    mode = setting("MOCK_PARAMS", "php8")
    if mode == "source":
        return {"doc": doc + "\n\n" + "\n".join("@param %s" % k for k in pdoc), "parameters": pdoc,
                "min": req, "max": len(decls), "return": ret, "signature": "%s(%s)" % (name, args_)}
    block = "/**\n * %s\n *\n" % doc
    for type_, dots, pname, default in decls:
        if pname in pdoc:
            block += " * @param %s $%s %s\n" % (type_ or "mixed", pname, pdoc[pname])
    block += " * @return %s\n */" % ret
    return {"doc": block, "parameters": [_reflected(i, d, mode == "php7") for i, d in enumerate(decls)],
            "min": req, "max": len(decls), "return": ret, "signature": _bracketed(name, decls)}


def reply(value, error=False, messages=()):
    return {"return": value, "error": error,
            "messages": [{"severity": s, "message": m} for s, m in messages]}


def fail(message):
    return reply(None, True, [(ERROR, message)])


def call(cmd, args):
    """Run one API call; returns the reply the panel socket would send."""
    cmd = cmd.replace(":", "_", 1).replace("-", "_")
    table = commands()
    shape = setting("MOCK_SHAPE", "grouped")
    imode = setting("MOCK_INFO", "bulk")
    arg = lambda i, default="": args[i] if len(args) > i else default

    if cmd in ("misc_list_commands", "misc_l"):
        names = sorted(n for n in table if _matches(n, arg(0)))
        if shape == "flat":
            return reply(names)
        if shape == "colon":
            return reply(["%s:%s" % (n.split("_", 1)[0], n.split("_", 1)[1].replace("_", "-")) for n in names])
        grouped = {}
        for n in names:
            mod, fn = n.split("_", 1)
            grouped.setdefault(mod, []).append(n if shape == "prefixed" else fn)
        return reply(grouped)
    if cmd in ("misc_command_info", "misc_i"):
        flt = arg(0)
        if imode == "none" or (imode in ("permodule", "single") and not flt):
            return fail("misc_command_info: filter required")
        names = sorted(n for n in table if _matches(n, flt))
        if imode in ("bulk", "single") and flt and len(names) == 1:
            return reply(_info(table, names[0]))
        return reply({n: _info(table, n) for n in names})
    if cmd == "scope_list":
        return reply(["cp.config", "cp.debug", "cp.bootstrapper", "dns.default-provider", "dns.default-provider-key",
                      "system.integrity-check", "system.distro", "net.hostname", "opcenter.account-cleanup"])
    if cmd == "mysql_list_databases":
        return reply(["example_wp", "example_shop", "example test"])
    if cmd == "mysql_list_users":
        return reply({"example_wp": {"localhost": {}}, "example_ro": {"localhost": {}}})
    if cmd == "common_get_service_value" and list(args[:2]) == ["aliases", "aliases"]:
        return reply(["blog-site.com", "shop.example.net"])
    if cmd == "common_whoami":
        return reply("admin")
    if cmd == "common_get_load":
        return reply({"1": "0.04", "5": "0.01", "15": "0.00"})
    if cmd == "common_get_uptime":
        return reply("25 days 10 mins")

    # commands that answer with their arguments, to show what was sent
    if cmd in ("test_echo", "test_named") or (cmd in ("file_copy", "admin_kill_site", "wordpress_install") and cmd in table):
        return reply(list(args))
    if cmd == "test_types":
        return reply({"int": 25, "float": 0.5, "whole": 3.0, "big": 1e25, "tiny": 0.00001, "yes": True, "no": False,
                      "nothing": None, "text": "it's a \"q\" /slash \u00e9", "list": [1, "two", [3, 4]],
                      "map": {"k": "v", "n": {"deep": [True]}}, "empty": [], "5": "five"})
    if cmd == "test_scalar":
        return reply({"string": "25 days 10 mins", "int": 42, "float": 1.5, "true": True, "false": False,
                      "null": None, "zero": 0, "empty": ""}.get(arg(0), "?"))
    if cmd == "test_warn":
        return reply("done", False, [(WARNING, "disk is nearly full"), (INFO, "fyi"), (DEPRECATED, "old call"), (DEBUG, "dbg")])
    if cmd == "test_fail":
        return reply(False, True, [(WARNING, "about to fail"), (ERROR, "first error"), (ERROR, "second error")])
    if cmd == "test_fail_bare":
        return reply(None, True, [])
    if cmd == "test_messages":
        return reply("done", False, [(SUCCESS, "all set"), (INFO, "fyi"), (WARNING, "disk is nearly full"), (DEPRECATED, "old call"), (REPORT, "sent to the administrator"), (DEBUG, "took 3 ms")])
    if cmd == "test_report":
        return reply(False, True, [(REPORT, "sent to the administrator")])
    if cmd == "test_fatal":
        return reply(False, True, [(ERROR, "first error"), (FATAL, "out of memory")])
    if cmd == "test_exception":
        return reply(False, True, [(SUCCESS, "first step done"), (EXCEPTION, "RuntimeException: boom\n  at step two"), (REPORT, "bug report filed")])
    if cmd == "test_odd":
        return reply("done", False, [(3, "neither one thing nor another")])
    if cmd == "test_sleep":
        time.sleep(float(arg(0, 0)))
        return reply(True)
    return fail("%s: command does not exist" % cmd)
