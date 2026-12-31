/*
 * Lets one debuggable app trust Tapline's certificate, for as long as its process lives.
 *
 * Android loads this into an app with `am attach-agent`, the way Android Studio's inspectors
 * get in, and refuses to do so for apps that are not debuggable. Nothing on the phone and
 * nothing in the app's files changes the app after it is closed.
 *
 * It adds one entry to the list of certificates in the app's network security configuration
 * (android.security.net.config), which every default TrustManager asks on each connection.
 *
 * Written without a C library, so one small file works on every Android version. JNI is a
 * table of functions with fixed positions; the ones needed are listed below.
 */

/* What the compiler may call on its own. */
__attribute__((visibility("hidden"))) void *memset(void *p, int c, __SIZE_TYPE__ n) {
    for (volatile char *b = p; n; n--) *b++ = (char)c;
    return p;
}
#ifdef __arm__
__attribute__((visibility("hidden"))) void __aeabi_unwind_cpp_pr0(void) {}
#endif

typedef void *obj;
typedef void *id;
typedef union { unsigned char z; int i; long long j; obj l; } value;
typedef const void *const **Env;

#define FN(env, n, ret, ...) ((ret(*)(Env, ##__VA_ARGS__))((*(env))[n]))
#define FindClass(e, n) FN(e, 6, obj, const char *)(e, n)
#define ExceptionOccurred(e) FN(e, 15, obj)(e)
#define ExceptionClear(e) FN(e, 17, void)(e)
#define IsSameObject(e, a, b) FN(e, 24, unsigned char, obj, obj)(e, a, b)
#define NewObject(e, c, m, a) FN(e, 30, obj, obj, id, const value *)(e, c, m, a)
#define GetObjectClass(e, o) FN(e, 31, obj, obj)(e, o)
#define GetMethodID(e, c, n, s) FN(e, 33, id, obj, const char *, const char *)(e, c, n, s)
#define CallObject(e, o, m, a) FN(e, 36, obj, obj, id, const value *)(e, o, m, a)
#define CallBoolean(e, o, m, a) FN(e, 39, unsigned char, obj, id, const value *)(e, o, m, a)
#define CallInt(e, o, m, a) FN(e, 51, int, obj, id, const value *)(e, o, m, a)
#define CallVoid(e, o, m, a) FN(e, 63, void, obj, id, const value *)(e, o, m, a)
#define GetFieldID(e, c, n, s) FN(e, 94, id, obj, const char *, const char *)(e, c, n, s)
#define GetObjectField(e, o, f) FN(e, 95, obj, obj, id)(e, o, f)
#define SetObjectField(e, o, f, v) FN(e, 104, void, obj, id, obj)(e, o, f, v)
#define GetStaticMethodID(e, c, n, s) FN(e, 113, id, obj, const char *, const char *)(e, c, n, s)
#define CallStaticObject(e, c, m, a) FN(e, 116, obj, obj, id, const value *)(e, c, m, a)
#define NewStringUTF(e, s) FN(e, 167, obj, const char *)(e, s)
#define ExceptionCheck(e) FN(e, 228, unsigned char)(e)
#define PushLocalFrame(e, n) FN(e, 19, int, int)(e, n)
#define PopLocalFrame(e) FN(e, 20, obj, obj)(e, 0)

#define ARGS(...) ((value[2]){__VA_ARGS__})

/* Any missing class or thrown exception ends the attempt; the reason is reported. */
#define TRY(x) do { x; if (ExceptionCheck(e)) return -1; } while (0)

#define PKG "android/security/net/config/"

static int added; /* Configurations changed in this process; attaching again does nothing. */

static obj make(Env e, const char *name, const char *signature, const value *args) {
    obj c = FindClass(e, name);
    id m = c ? GetMethodID(e, c, "<init>", signature) : 0;
    return m ? NewObject(e, c, m, args) : 0;
}

/* A KeyStore that holds only our certificate. */
static int key_store(Env e, const char *path, obj *out) {
    obj factory, in, cert, store, c;
    id m;
    TRY(in = make(e, "java/io/FileInputStream", "(Ljava/lang/String;)V", &(value){.l = NewStringUTF(e, path)}));
    TRY(c = FindClass(e, "java/security/cert/CertificateFactory"));
    TRY(m = GetStaticMethodID(e, c, "getInstance", "(Ljava/lang/String;)Ljava/security/cert/CertificateFactory;"));
    TRY(factory = CallStaticObject(e, c, m, &(value){.l = NewStringUTF(e, "X.509")}));
    TRY(m = GetMethodID(e, c, "generateCertificate", "(Ljava/io/InputStream;)Ljava/security/cert/Certificate;"));
    TRY(cert = CallObject(e, factory, m, &(value){.l = in}));
    TRY(m = GetMethodID(e, GetObjectClass(e, in), "close", "()V"));
    TRY(CallVoid(e, in, m, 0));

    TRY(c = FindClass(e, "java/security/KeyStore"));
    TRY(m = GetStaticMethodID(e, c, "getDefaultType", "()Ljava/lang/String;"));
    obj type;
    TRY(type = CallStaticObject(e, c, m, 0));
    TRY(m = GetStaticMethodID(e, c, "getInstance", "(Ljava/lang/String;)Ljava/security/KeyStore;"));
    TRY(store = CallStaticObject(e, c, m, &(value){.l = type}));
    TRY(m = GetMethodID(e, c, "load", "(Ljava/io/InputStream;[C)V"));
    TRY(CallVoid(e, store, m, ARGS({.l = 0}, {.l = 0})));
    TRY(m = GetMethodID(e, c, "setCertificateEntry", "(Ljava/lang/String;Ljava/security/cert/Certificate;)V"));
    TRY(CallVoid(e, store, m, ARGS({.l = NewStringUTF(e, "tapline")}, {.l = cert})));
    *out = store;
    return 0;
}

static int trust(Env e, obj config, obj entry) {
    if (!config) return 0;
    obj c = GetObjectClass(e, config), old, list, list_class;
    id refs, anchors, m;
    TRY(refs = GetFieldID(e, c, "mCertificatesEntryRefs", "Ljava/util/List;"));
    TRY(anchors = GetFieldID(e, c, "mAnchors", "Ljava/util/Set;"));
    old = GetObjectField(e, config, refs);
    if (ExceptionCheck(e)) return -1;
    TRY(list_class = FindClass(e, "java/util/List"));
    TRY(m = GetMethodID(e, list_class, "size", "()I"));
    int size;
    TRY(size = CallInt(e, old, m, 0));
    if (size > 0) {
        obj first;
        TRY(m = GetMethodID(e, list_class, "get", "(I)Ljava/lang/Object;"));
        TRY(first = CallObject(e, old, m, &(value){.i = 0}));
        if (IsSameObject(e, first, entry)) return 0; /* Several domains share a configuration. */
    }
    /* A copy: connections may be reading the old list right now. Entries that override pins go
     * first, as Android itself sorts them. */
    TRY(list = make(e, "java/util/ArrayList", "(Ljava/util/Collection;)V", &(value){.l = old}));
    TRY(m = GetMethodID(e, list_class, "add", "(ILjava/lang/Object;)V"));
    TRY(CallVoid(e, list, m, ARGS({.i = 0}, {.l = entry})));
    SetObjectField(e, config, refs, list);
    SetObjectField(e, config, anchors, 0); /* Worked out again when needed. */
    added++;
    return 0;
}

static int install(Env e, const char *path) {
    obj store, source, entry, c, app, configs, pair, it;
    id m, f;
    if (key_store(e, path, &store)) return -1;
    TRY(source = make(e, PKG "KeyStoreCertificateSource", "(Ljava/security/KeyStore;)V", &(value){.l = store}));
    value args[3] = {{.l = source}, {.z = 1}, {.z = 1}}; /* Overrides pins; no transparency logs. */
    entry = make(e, PKG "CertificatesEntryRef", "(L" PKG "CertificateSource;ZZ)V", args);
    if (!entry) { /* Before Android 16. */
        ExceptionClear(e);
        TRY(entry = make(e, PKG "CertificatesEntryRef", "(L" PKG "CertificateSource;Z)V", args));
    }
    TRY(c = FindClass(e, PKG "ApplicationConfig"));
    TRY(m = GetStaticMethodID(e, c, "getDefaultInstance", "()L" PKG "ApplicationConfig;"));
    TRY(app = CallStaticObject(e, c, m, 0));
    if (!app) return -2;
    TRY(m = GetMethodID(e, c, "ensureInitialized", "()V"));
    TRY(CallVoid(e, app, m, 0));
    TRY(f = GetFieldID(e, c, "mDefaultConfig", "L" PKG "NetworkSecurityConfig;"));
    if (trust(e, GetObjectField(e, app, f), entry)) return -1;

    TRY(f = GetFieldID(e, c, "mConfigs", "Ljava/util/Set;"));
    configs = GetObjectField(e, app, f);
    if (!configs) return 0;
    TRY(c = FindClass(e, "java/util/Set"));
    TRY(m = GetMethodID(e, c, "iterator", "()Ljava/util/Iterator;"));
    TRY(it = CallObject(e, configs, m, 0));
    TRY(c = FindClass(e, "java/util/Iterator"));
    id has_next, next;
    TRY(has_next = GetMethodID(e, c, "hasNext", "()Z"));
    TRY(next = GetMethodID(e, c, "next", "()Ljava/lang/Object;"));
    TRY(c = FindClass(e, "android/util/Pair"));
    TRY(f = GetFieldID(e, c, "second", "Ljava/lang/Object;"));
    for (;;) {
        int more;
        TRY(more = CallBoolean(e, it, has_next, 0));
        if (!more) return 0;
        if (PushLocalFrame(e, 16)) return -1;
        TRY(pair = CallObject(e, it, next, 0));
        int r = pair ? trust(e, GetObjectField(e, pair, f), entry) : 0;
        if (r) return r;
        PopLocalFrame(e);
    }
}

/* Leaves "ok" or the reason next to the certificate, where Tapline reads it. */
static int report(Env e, const char *path, int result, obj error) {
    obj text = 0, name, writer, c;
    id m;
    if (result == 0) {
        text = NewStringUTF(e, "ok");
    } else if (error) {
        TRY(c = FindClass(e, "java/lang/Object"));
        TRY(m = GetMethodID(e, c, "toString", "()Ljava/lang/String;"));
        TRY(text = CallObject(e, error, m, 0));
    }
    if (!text) text = NewStringUTF(e, "the app has no network configuration yet");
    TRY(c = FindClass(e, "java/lang/String"));
    TRY(m = GetMethodID(e, c, "concat", "(Ljava/lang/String;)Ljava/lang/String;"));
    TRY(name = CallObject(e, NewStringUTF(e, path), m, &(value){.l = NewStringUTF(e, ".result")}));
    TRY(writer = make(e, "java/io/FileWriter", "(Ljava/lang/String;)V", &(value){.l = name}));
    TRY(c = GetObjectClass(e, writer));
    TRY(m = GetMethodID(e, c, "write", "(Ljava/lang/String;)V"));
    TRY(CallVoid(e, writer, m, &(value){.l = text}));
    TRY(m = GetMethodID(e, c, "close", "()V"));
    TRY(CallVoid(e, writer, m, 0));
    return 0;
}

__attribute__((visibility("default"))) int Agent_OnAttach(void *vm, char *path, void *reserved) {
    (void)reserved;
    Env e = 0;
    if (!path || ((int (*)(void *, void **, int))(*(const void *const **)vm)[6])(vm, (void **)&e, 0x00010006) != 0) return 0;
    if (PushLocalFrame(e, 64) != 0) { ExceptionClear(e); return 0; }
    int result = added ? 0 : install(e, path);
    obj error = ExceptionOccurred(e);
    ExceptionClear(e);
    report(e, path, result, error);
    ExceptionClear(e); /* The app must never see a failure of ours. */
    PopLocalFrame(e);
    return 0;
}
