// SPDX-License-Identifier: Apache-2.0
// Checks Hitpad.driver without installing it: loads the bundle through CFPlugIn, as the
// audio server does, and behaves like a host. Written in C with the SDK headers on purpose:
// this way a mistake in src/ffi.rs cannot hide in shared definitions.
// Run: scripts/build-driver.sh --check
#include <CoreAudio/AudioServerPlugIn.h>
#include <mach/mach_time.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int checks, failures;
#define CHECK(ok, ...) do { checks++; if (!(ok)) { failures++; printf("  FAILED %d: ", __LINE__); printf(__VA_ARGS__); puts(""); } } while (0)

static AudioServerPlugInDriverRef drv;
#define D (*drv)
enum { PERIOD = 16384, LAP = 32768, ANY = 0 };
static AudioObjectID mic, feed, mic_stream, feed_stream;

// ---------- host ----------
static int notified, storage_calls;
static OSStatus h_changed(AudioServerPlugInHostRef h, AudioObjectID o, UInt32 n, const AudioObjectPropertyAddress *a) { notified++; return 0; }
static OSStatus h_copy(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef *d) { storage_calls++; *d = NULL; return 0; }
static OSStatus h_write(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef d) { storage_calls++; return 0; }
static OSStatus h_delete(AudioServerPlugInHostRef h, CFStringRef k) { storage_calls++; return 0; }
static OSStatus h_request(AudioServerPlugInHostRef h, AudioObjectID o, UInt64 a, void *i) { return 0; }
static const AudioServerPlugInHostInterface host = { h_changed, h_copy, h_write, h_delete, h_request };

// ---------- properties ----------
enum Kind { FIXED, LIST, STRING };
struct Prop { UInt32 sel; enum Kind kind; UInt32 item; };
static const struct Prop props[] = {
    { kAudioObjectPropertyBaseClass, FIXED, 4 }, { kAudioObjectPropertyClass, FIXED, 4 }, { kAudioObjectPropertyOwner, FIXED, 4 },
    { kAudioObjectPropertyName, STRING, 8 }, { kAudioObjectPropertyManufacturer, STRING, 8 }, { kAudioObjectPropertyModelName, STRING, 8 },
    { kAudioObjectPropertyElementName, STRING, 8 }, { kAudioObjectPropertyOwnedObjects, LIST, 4 },
    { kAudioObjectPropertyCustomPropertyInfoList, LIST, sizeof(AudioServerPlugInCustomPropertyInfo) },
    { kAudioPlugInPropertyBundleID, STRING, 8 }, { kAudioPlugInPropertyDeviceList, LIST, 4 }, { kAudioPlugInPropertyTranslateUIDToDevice, FIXED, 4 },
    { kAudioPlugInPropertyBoxList, LIST, 4 }, { kAudioPlugInPropertyTranslateUIDToBox, FIXED, 4 }, { kAudioPlugInPropertyClockDeviceList, LIST, 4 },
    { kAudioPlugInPropertyTranslateUIDToClockDevice, FIXED, 4 }, { kAudioPlugInPropertyResourceBundle, STRING, 8 },
    { kAudioDevicePropertyDeviceUID, STRING, 8 }, { kAudioDevicePropertyModelUID, STRING, 8 }, { kAudioDevicePropertyTransportType, FIXED, 4 },
    { kAudioDevicePropertyRelatedDevices, LIST, 4 }, { kAudioDevicePropertyClockDomain, FIXED, 4 }, { kAudioDevicePropertyDeviceIsAlive, FIXED, 4 },
    { kAudioDevicePropertyDeviceIsRunning, FIXED, 4 }, { kAudioDevicePropertyDeviceCanBeDefaultDevice, FIXED, 4 },
    { kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, FIXED, 4 }, { kAudioDevicePropertyLatency, FIXED, 4 }, { kAudioDevicePropertyStreams, LIST, 4 },
    { kAudioObjectPropertyControlList, LIST, 4 }, { kAudioDevicePropertySafetyOffset, FIXED, 4 }, { kAudioDevicePropertyNominalSampleRate, FIXED, 8 },
    { kAudioDevicePropertyAvailableNominalSampleRates, LIST, sizeof(AudioValueRange) }, { kAudioDevicePropertyIcon, STRING, 8 },
    { kAudioDevicePropertyIsHidden, FIXED, 4 }, { kAudioDevicePropertyPreferredChannelsForStereo, FIXED, 8 },
    { kAudioDevicePropertyPreferredChannelLayout, FIXED, offsetof(AudioChannelLayout, mChannelDescriptions) + 2 * sizeof(AudioChannelDescription) },
    // WantsControlsRestored and WantsStreamFormatsRestored. The SDK of macOS 15 has no names for them.
    { 'resc', FIXED, 4 }, { 'resf', FIXED, 4 },
    { kAudioDevicePropertyZeroTimeStampPeriod, FIXED, 4 }, { kAudioDevicePropertyClockAlgorithm, FIXED, 4 }, { kAudioDevicePropertyClockIsStable, FIXED, 4 },
    { kAudioStreamPropertyIsActive, FIXED, 4 }, { kAudioStreamPropertyDirection, FIXED, 4 }, { kAudioStreamPropertyTerminalType, FIXED, 4 },
    { kAudioStreamPropertyStartingChannel, FIXED, 4 }, { kAudioStreamPropertyVirtualFormat, FIXED, sizeof(AudioStreamBasicDescription) },
    { kAudioStreamPropertyPhysicalFormat, FIXED, sizeof(AudioStreamBasicDescription) },
    { kAudioStreamPropertyAvailableVirtualFormats, LIST, sizeof(AudioStreamRangedDescription) },
    { kAudioStreamPropertyAvailablePhysicalFormats, LIST, sizeof(AudioStreamRangedDescription) }, { 'zzzz', FIXED, 4 },
};
#define COUNT(a) (sizeof(a) / sizeof *(a))
static const UInt32 scopes[] = { kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput };
static const UInt32 need_plugin[] = { kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner, kAudioObjectPropertyManufacturer,
    kAudioObjectPropertyOwnedObjects, kAudioPlugInPropertyBoxList, kAudioPlugInPropertyTranslateUIDToBox, kAudioPlugInPropertyDeviceList,
    kAudioPlugInPropertyTranslateUIDToDevice, kAudioPlugInPropertyResourceBundle };
// The set of required properties is from Apple's example. Volume, icon, channel names are optional.
static const UInt32 need_device[] = { kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner, kAudioObjectPropertyName,
    kAudioObjectPropertyManufacturer, kAudioObjectPropertyOwnedObjects, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyModelUID,
    kAudioDevicePropertyTransportType, kAudioDevicePropertyRelatedDevices, kAudioDevicePropertyClockDomain, kAudioDevicePropertyDeviceIsAlive,
    kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyControlList, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertyAvailableNominalSampleRates, kAudioDevicePropertyIsHidden, kAudioDevicePropertyZeroTimeStampPeriod, kAudioDevicePropertyStreams };
static const UInt32 need_sides[] = { kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioDevicePropertyDeviceCanBeDefaultSystemDevice,
    kAudioDevicePropertyLatency, kAudioDevicePropertySafetyOffset };
static const UInt32 need_stream[] = { kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner, kAudioObjectPropertyOwnedObjects,
    kAudioObjectPropertyName, kAudioStreamPropertyIsActive, kAudioStreamPropertyDirection, kAudioStreamPropertyTerminalType,
    kAudioStreamPropertyStartingChannel, kAudioStreamPropertyLatency, kAudioStreamPropertyVirtualFormat, kAudioStreamPropertyPhysicalFormat,
    kAudioStreamPropertyAvailableVirtualFormats, kAudioStreamPropertyAvailablePhysicalFormats };

static const char *cc(UInt32 v) { static char b[8][5]; static int i; char *s = b[i++ & 7]; for (int k = 0; k < 4; k++) s[k] = (char)(v >> (24 - 8 * k)); return s; }
static OSStatus get(AudioObjectID o, UInt32 sel, UInt32 scope, UInt32 cap, UInt32 *used, void *out) {
    AudioObjectPropertyAddress a = { sel, scope, 0 };
    return D->GetPropertyData(drv, o, 0, &a, 0, NULL, cap, used, out);
}
static UInt32 u32(AudioObjectID o, UInt32 sel, UInt32 scope) { UInt32 v = 0xDEADBEEF, used = 0; CHECK(!get(o, sel, scope, 4, &used, &v) && used == 4, "%u %s", o, cc(sel)); return v; }
static bool text_is(AudioObjectID o, UInt32 sel, const char *want) {
    CFStringRef s = NULL; UInt32 used = 0; char buf[128] = "";
    if (get(o, sel, kAudioObjectPropertyScopeGlobal, 8, &used, &s) || !s) return false;
    CFStringGetCString(s, buf, sizeof buf, kCFStringEncodingUTF8); CFRelease(s);
    return !strcmp(buf, want);
}
static bool has(AudioObjectID o, UInt32 sel, UInt32 scope) { AudioObjectPropertyAddress a = { sel, scope, 0 }; return D->HasProperty(drv, o, 0, &a); }

static void check_property(AudioObjectID o, const struct Prop *p, UInt32 scope) {
    AudioObjectPropertyAddress a = { p->sel, scope, 0 };
    UInt8 buf[256]; UInt32 size = 77, used = 77; Boolean settable = 9;
    CFStringRef uid = CFSTR("HitpadFeed_UID");
    UInt32 qs = p->sel == kAudioPlugInPropertyTranslateUIDToDevice ? 8 : 0; const void *q = qs ? &uid : NULL;
    if (!D->HasProperty(drv, o, 0, &a)) {
        OSStatus who = kAudioHardwareUnknownPropertyError;
        CHECK(D->IsPropertySettable(drv, o, 0, &a, &settable) == who && D->GetPropertyDataSize(drv, o, 0, &a, 0, NULL, &size) == who
              && D->GetPropertyData(drv, o, 0, &a, 0, NULL, sizeof buf, &used, buf) == who
              && D->SetPropertyData(drv, o, 0, &a, 0, NULL, 4, buf) == who, "%u %s: no such property, but the answer is not who?", o, cc(p->sel));
        return;
    }
    CHECK(!D->IsPropertySettable(drv, o, 0, &a, &settable) && settable <= 1, "%u %s settable", o, cc(p->sel));
    CHECK(!D->GetPropertyDataSize(drv, o, 0, &a, qs, q, &size), "%u %s size", o, cc(p->sel));
    CHECK(p->kind == LIST ? size % p->item == 0 : size == p->item, "%u %s: size %u, the SDK says %u", o, cc(p->sel), size, p->item);
    for (UInt32 cap = 0; cap <= size + 16; cap++) {
        memset(buf, 0xA5, sizeof buf);
        used = 77;
        OSStatus e = D->GetPropertyData(drv, o, 0, &a, qs, q, cap, &used, buf);
        UInt32 want = cap >= size ? size : p->kind == LIST ? cap / p->item * p->item : 0;
        if (p->kind == LIST || cap >= size) CHECK(!e && used == want, "%u %s: buffer %u, error %s, gave %u of %u", o, cc(p->sel), cap, cc(e), used, want);
        else CHECK(e == kAudioHardwareBadPropertySizeError, "%u %s: buffer %u is too small, but the error is %s", o, cc(p->sel), cap, cc(e));
        for (UInt32 i = want; i < sizeof buf; i++) if (buf[i] != 0xA5) { CHECK(0, "%u %s: wrote past the buffer", o, cc(p->sel)); break; }
        if (!e && p->kind == STRING) { CFStringRef s; memcpy(&s, buf, 8); CHECK(s && CFGetTypeID(s) == CFStringGetTypeID(), "%u %s is not a string", o, cc(p->sel)); if (s) CFRelease(s); }
    }
}

static int walk(AudioObjectID o, AudioObjectID owner) {
    CHECK(u32(o, kAudioObjectPropertyOwner, kAudioObjectPropertyScopeGlobal) == owner, "owner %u", o);
    for (size_t p = 0; p < COUNT(props); p++) for (size_t s = 0; s < COUNT(scopes); s++) check_property(o, &props[p], scopes[s]);
    UInt32 cls = u32(o, kAudioObjectPropertyClass, kAudioObjectPropertyScopeGlobal), glob = kAudioObjectPropertyScopeGlobal;
    if (cls == kAudioPlugInClassID) for (size_t i = 0; i < COUNT(need_plugin); i++) CHECK(has(o, need_plugin[i], glob), "the plug-in needs %s", cc(need_plugin[i]));
    else if (cls == kAudioDeviceClassID) {
        for (size_t i = 0; i < COUNT(need_device); i++) CHECK(has(o, need_device[i], glob), "a device needs %s", cc(need_device[i]));
        for (size_t i = 0; i < COUNT(need_sides); i++) for (int s = 1; s < 3; s++) CHECK(has(o, need_sides[i], scopes[s]), "a device needs %s", cc(need_sides[i]));
    } else if (cls == kAudioStreamClassID) for (size_t i = 0; i < COUNT(need_stream); i++) CHECK(has(o, need_stream[i], glob), "a stream needs %s", cc(need_stream[i]));
    else CHECK(0, "unknown class %s", cc(cls));
    AudioObjectID kids[16]; UInt32 used = 0; int n = 1;
    CHECK(!get(o, kAudioObjectPropertyOwnedObjects, glob, sizeof kids, &used, kids), "children %u", o);
    for (UInt32 i = 0; i < used / 4; i++) n += walk(kids[i], o);
    return n;
}

static AudioObjectID by_uid(CFStringRef uid) {
    AudioObjectPropertyAddress a = { kAudioPlugInPropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal, 0 }; AudioObjectID id = 99; UInt32 used;
    CHECK(!D->GetPropertyData(drv, 1, 0, &a, 8, &uid, 4, &used, &id), "uid -> device");
    return id;
}

static void check_values(void) {
    const UInt32 g = kAudioObjectPropertyScopeGlobal, in = kAudioObjectPropertyScopeInput, out = kAudioObjectPropertyScopeOutput; UInt32 used, id;
    mic = by_uid(CFSTR("HitpadMicrophone_UID")); feed = by_uid(CFSTR("HitpadFeed_UID"));
    CHECK(mic && feed && mic != feed && !by_uid(CFSTR("no such one")), "lookup by UID");
    AudioObjectPropertyAddress a = { kAudioPlugInPropertyTranslateUIDToDevice, g, 0 }; CFStringRef none = NULL;
    CHECK(D->GetPropertyData(drv, 1, 0, &a, 0, NULL, 4, &used, &id) == kAudioHardwareBadPropertySizeError, "UID without a qualifier");
    CHECK(!D->GetPropertyData(drv, 1, 0, &a, 8, &none, 4, &used, &id) && id == 0, "UID NULL");
    CHECK(text_is(mic, kAudioObjectPropertyName, "Hitpad Microphone") && text_is(feed, kAudioObjectPropertyName, "Hitpad Feed"), "names");
    CHECK(text_is(mic, kAudioDevicePropertyDeviceUID, "HitpadMicrophone_UID") && text_is(feed, kAudioDevicePropertyDeviceUID, "HitpadFeed_UID"), "UID");
    CHECK(!u32(mic, kAudioDevicePropertyIsHidden, g) && u32(feed, kAudioDevicePropertyIsHidden, g) == 1, "only Feed is hidden");
    CHECK(u32(mic, kAudioDevicePropertyDeviceCanBeDefaultDevice, in) == 1 && !u32(mic, kAudioDevicePropertyDeviceCanBeDefaultDevice, out), "microphone as default");
    CHECK(!u32(feed, kAudioDevicePropertyDeviceCanBeDefaultDevice, in) && !u32(feed, kAudioDevicePropertyDeviceCanBeDefaultDevice, out), "Feed is never a default");
    CHECK(!u32(feed, kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, out), "Feed is not for system sounds");
    CHECK(u32(mic, kAudioDevicePropertyClockDomain, g) && u32(mic, kAudioDevicePropertyClockDomain, g) == u32(feed, kAudioDevicePropertyClockDomain, g), "shared clock");
    CHECK(u32(mic, kAudioDevicePropertyTransportType, g) == kAudioDeviceTransportTypeVirtual && u32(mic, kAudioDevicePropertyClockAlgorithm, g) == kAudioDeviceClockAlgorithmRaw, "transport, clock");
    CHECK(u32(mic, kAudioDevicePropertyZeroTimeStampPeriod, g) == PERIOD && PERIOD >= 10923, "zero stamp period");
    CHECK(!get(mic, kAudioDevicePropertyStreams, in, 4, &used, &mic_stream) && used == 4, "input stream");
    CHECK(!get(feed, kAudioDevicePropertyStreams, out, 4, &used, &feed_stream) && used == 4, "output stream");
    CHECK(!get(mic, kAudioDevicePropertyStreams, out, 4, &used, &id) && !used && !get(feed, kAudioDevicePropertyStreams, in, 4, &used, &id) && !used, "the other sides are empty");
    CHECK(u32(mic_stream, kAudioStreamPropertyDirection, g) == 1 && u32(feed_stream, kAudioStreamPropertyDirection, g) == 0, "directions");
    AudioStreamBasicDescription f = { 0 }, want = { 48000, kAudioFormatLinearPCM, kAudioFormatFlagsNativeFloatPacked, 8, 1, 8, 2, 32, 0 }; Float64 rate = 0;
    CHECK(!get(mic_stream, kAudioStreamPropertyVirtualFormat, g, sizeof f, &used, &f) && !memcmp(&f, &want, sizeof f), "format");
    CHECK(!get(feed, kAudioDevicePropertyNominalSampleRate, g, 8, &used, &rate) && rate == 48000, "sample rate");
    struct { AudioChannelLayout l; AudioChannelDescription more; } layout;
    CHECK(!get(mic, kAudioDevicePropertyPreferredChannelLayout, in, sizeof layout, &used, &layout) && layout.l.mNumberChannelDescriptions == 2
          && layout.l.mChannelDescriptions[0].mChannelLabel == kAudioChannelLabel_Left && layout.l.mChannelDescriptions[1].mChannelLabel == kAudioChannelLabel_Right, "channel layout");

    a.mSelector = kAudioDevicePropertyNominalSampleRate; rate = 48000;
    CHECK(!D->SetPropertyData(drv, mic, 0, &a, 0, NULL, 8, &rate), "48000 is accepted"); rate = 44100;
    CHECK(D->SetPropertyData(drv, mic, 0, &a, 0, NULL, 8, &rate) == kAudioHardwareIllegalOperationError, "44100 is rejected");
    CHECK(D->SetPropertyData(drv, mic, 0, &a, 0, NULL, 4, &rate) == kAudioHardwareBadPropertySizeError, "size of the sample rate");
    a.mSelector = kAudioStreamPropertyPhysicalFormat;
    CHECK(!D->SetPropertyData(drv, feed_stream, 0, &a, 0, NULL, sizeof f, &f), "the same format"); f.mChannelsPerFrame = 1;
    CHECK(D->SetPropertyData(drv, feed_stream, 0, &a, 0, NULL, sizeof f, &f) == kAudioDeviceUnsupportedFormatError, "another format");
    a.mSelector = kAudioObjectPropertyName;
    CHECK(D->SetPropertyData(drv, mic, 0, &a, 0, NULL, 8, &f) == kAudioHardwareIllegalOperationError, "the name does not change");
    a.mSelector = kAudioStreamPropertyIsActive; UInt32 off = 0, on = 1;
    CHECK(!D->SetPropertyData(drv, mic_stream, 0, &a, 0, NULL, 4, &off) && !u32(mic_stream, kAudioStreamPropertyIsActive, g) && u32(feed_stream, kAudioStreamPropertyIsActive, g), "stream turned off");
    CHECK(!D->SetPropertyData(drv, mic_stream, 0, &a, 0, NULL, 4, &on) && !D->SetPropertyData(drv, mic_stream, 0, &a, 0, NULL, 4, &on) && notified == 2, "%d notifications, expected 2", notified);

    Boolean b; AudioServerPlugInDriverInterface *stray = NULL; AudioServerPlugInDriverRef wrong = &stray; AudioServerPlugInClientInfo client = { 7, getpid(), true, CFSTR("dev.hitpad.harness") };
    CHECK(!D->HasProperty(drv, 99, 0, &a) && !D->HasProperty(drv, mic, 0, NULL) && !D->HasProperty(wrong, mic, 0, &a), "HasProperty and junk");
    CHECK(D->GetPropertyDataSize(drv, 99, 0, &a, 0, NULL, &used) == kAudioHardwareBadObjectError && D->IsPropertySettable(drv, mic_stream, 0, &a, NULL) == kAudioHardwareIllegalOperationError
          && D->GetPropertyData(drv, mic_stream, 0, &a, 0, NULL, 4, NULL, &b) == kAudioHardwareIllegalOperationError && D->GetPropertyData(drv, mic_stream, 0, &a, 0, NULL, 4, &used, NULL) == kAudioHardwareIllegalOperationError, "null pointers");
    CHECK(!D->AddDeviceClient(drv, mic, &client) && !D->RemoveDeviceClient(drv, mic, &client) && D->AddDeviceClient(drv, 99, &client) == kAudioHardwareBadObjectError, "clients");
    CHECK(D->CreateDevice(drv, NULL, &client, &id) == kAudioHardwareUnsupportedOperationError && D->DestroyDevice(drv, mic) == kAudioHardwareUnsupportedOperationError, "creating devices");
    CHECK(!D->PerformDeviceConfigurationChange(drv, mic, 0, NULL) && !D->AbortDeviceConfigurationChange(drv, mic, 0, NULL), "reconfiguration");
}

// ---------- sound ----------
typedef struct { Float32 l, r; } Frame;
static Frame sine(SInt64 t) { double p = 2 * M_PI * 440 * (double)t / 48000; return (Frame){ (Float32)(0.5 * sin(p)), (Float32)(0.25 * cos(p)) }; }
static OSStatus io(AudioObjectID dev, AudioObjectID stream, UInt32 op, SInt64 t, UInt32 n, void *buf) {
    AudioServerPlugInIOCycleInfo c; memset(&c, 0, sizeof c); c.mNominalIOBufferFrameSize = n;
    // The time of the other side is wrong on purpose: the driver must take its own.
    c.mInputTime.mSampleTime = op == kAudioServerPlugInIOOperationReadInput ? (Float64)t : -1e9;
    c.mOutputTime.mSampleTime = op == kAudioServerPlugInIOOperationWriteMix ? (Float64)t : -1e9;
    OSStatus e = D->BeginIOOperation(drv, dev, 1, op, n, &c);
    if (!e) e = D->DoIOOperation(drv, dev, stream, 1, op, n, &c, buf, NULL);
    return e ? e : D->EndIOOperation(drv, dev, 1, op, n, &c);
}
static Frame buf_w[4096], buf_r[4096];
static void write_at(SInt64 t, UInt32 n) { for (UInt32 i = 0; i < n; i++) buf_w[i] = sine(t + i); CHECK(!io(feed, feed_stream, kAudioServerPlugInIOOperationWriteMix, t, n, buf_w), "write"); }
/// How many frames in [t, t+n) did not match the sine (or silence) bit for bit.
static UInt32 wrong_at(SInt64 t, UInt32 n, bool silent) {
    memset(buf_r, 0xA5, sizeof buf_r); UInt32 bad = 0;
    CHECK(!io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, t, n, buf_r), "read");
    for (UInt32 i = 0; i < n; i++) { Frame want = silent ? (Frame){ 0, 0 } : sine(t + i); bad += !!memcmp(&buf_r[i], &want, sizeof want); }
    return bad;
}
static bool start(AudioObjectID d) { return !D->StartIO(drv, d, 1); }
static bool stop(AudioObjectID d) { return !D->StopIO(drv, d, 1); }
static UInt64 seed_of(AudioObjectID d) { Float64 s; UInt64 h, seed = 0; CHECK(!D->GetZeroTimeStamp(drv, d, 1, &s, &h, &seed), "zero stamp"); return seed; }

static void check_audio(void) {
    static const UInt32 ops[] = { kAudioServerPlugInIOOperationThread, kAudioServerPlugInIOOperationCycle, kAudioServerPlugInIOOperationReadInput, kAudioServerPlugInIOOperationConvertInput,
        kAudioServerPlugInIOOperationProcessInput, kAudioServerPlugInIOOperationProcessOutput, kAudioServerPlugInIOOperationMixOutput, kAudioServerPlugInIOOperationProcessMix,
        kAudioServerPlugInIOOperationConvertMix, kAudioServerPlugInIOOperationWriteMix };
    for (size_t i = 0; i < COUNT(ops); i++) {
        Boolean m = 9, f = 9, pm = 9, pf = 9;
        CHECK(!D->WillDoIOOperation(drv, mic, 1, ops[i], &m, &pm) && !D->WillDoIOOperation(drv, feed, 1, ops[i], &f, &pf) && pm == 1 && pf == 1
              && m == (ops[i] == kAudioServerPlugInIOOperationReadInput) && f == (ops[i] == kAudioServerPlugInIOOperationWriteMix), "operation %s", cc(ops[i]));
    }
    CHECK(D->StopIO(drv, mic, 1) == kAudioHardwareIllegalOperationError && D->StartIO(drv, 99, 1) == kAudioHardwareBadObjectError, "extra StopIO");
    CHECK(start(mic) && !u32(feed, kAudioDevicePropertyDeviceIsRunning, 'glob') && start(feed) && u32(feed, kAudioDevicePropertyDeviceIsRunning, 'glob') == 1, "start");
    CHECK(io(mic, feed_stream, kAudioServerPlugInIOOperationReadInput, 0, 8, buf_r) == kAudioHardwareBadObjectError, "a stream of the other device");
    CHECK(!wrong_at(-512, 512, true) && !wrong_at(0, 512, true), "silent before the first write");

    // The writer is two buffers ahead, readers differ in size and lag. Four laps of the ring.
    UInt32 bad = 0; SInt64 a = 0, b = 0, w = 0;
    for (; w < 4 * LAP; w += 512) {
        write_at(w, 512);
        for (; a + 256 <= w - 512; a += 256) bad += wrong_at(a, 256, false);
        for (; b + 441 <= w - 4096; b += 441) bad += wrong_at(b, 441, false);
    }
    CHECK(!bad, "two readers: %u frames differ", bad);
    printf("  sine: %lld and %lld frames bit for bit for two readers, %d laps of the ring\n", a, b, 4);
    CHECK(!wrong_at(w - 64, 64, false) && !wrong_at(w, 4096, true), "silent past the end of the writing");
    for (SInt64 t = w; t < w + 3 * LAP; t += 4096) bad += wrong_at(t, 4096, true);
    CHECK(!bad, "the writer stopped, but %u old frames are heard", bad);

    SInt64 t = w + 3 * LAP; write_at(t, 512); write_at(t + 1512, 512);
    CHECK(!wrong_at(t, 512, false) && !wrong_at(t + 512, 1000, true) && !wrong_at(t + 1512, 512, false), "the writer jumps ahead");
    write_at(t + 10 * LAP + 5, 512);
    CHECK(!wrong_at(t + 10 * LAP - 507, 512, true) && !wrong_at(t + 10 * LAP + 5, 512, false) && !wrong_at(t, 5, false) && !wrong_at(t + 5, 507, true), "a jump across laps");
    t = 100LL * LAP - 1000; write_at(t, 4096);
    CHECK(!wrong_at(t, 4096, false) && !wrong_at(t, 4096, false), "the edge of the ring, buffer 4096");
    write_at(7000, 512); UInt64 seed = seed_of(mic);
    CHECK(stop(feed) && !wrong_at(7000, 512, false) && start(feed) && !wrong_at(7000, 512, false) && seed_of(feed) == seed, "restarting Feed with a live microphone does not break the timeline");
    CHECK(stop(feed) && stop(mic) && start(feed) && start(mic) && seed_of(mic) == seed + 1 && !wrong_at(7000, 512, true), "after a full stop the timeline is new and the old sound is gone");
    CHECK(start(mic) && stop(mic) && u32(mic, kAudioDevicePropertyDeviceIsRunning, 'glob') == 1 && stop(mic) && !u32(mic, kAudioDevicePropertyDeviceIsRunning, 'glob') && stop(feed), "client count");
}

/// The writer races around faster than real time, the readers read at random:
/// every frame is either silence or exactly the one written for that time.
static atomic_llong head; static atomic_bool done; static atomic_int torn; static atomic_llong heard;
static Frame coded(SInt64 t) { UInt64 h = (UInt64)t * 0x9E3779B97F4A7C15ull | 1; Frame f; memcpy(&f, &h, 8); return f; }
static void *racer(void *arg) {
    Frame buf[512]; unsigned x = (unsigned)(uintptr_t)arg;
    while (!done) {
        SInt64 t = head - 2 * LAP + (SInt64)(rand_r(&x) % (2 * LAP + 1024));
        if (io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, t, 512, buf)) torn++;
        for (int i = 0; i < 512; i++) { static const Frame zero; Frame want = coded(t + i); if (!memcmp(&buf[i], &want, 8)) heard++; else if (memcmp(&buf[i], &zero, 8)) torn++; }
    }
    return NULL;
}
static void check_race(void) {
    CHECK(start(mic) && start(feed), "start"); pthread_t readers[3]; Frame buf[512];
    for (uintptr_t i = 0; i < 3; i++) pthread_create(&readers[i], NULL, racer, (void *)(i + 1));
    for (int cycle = 0; cycle < 200000; cycle++) { for (int i = 0; i < 512; i++) buf[i] = coded(head + i); io(feed, feed_stream, kAudioServerPlugInIOOperationWriteMix, head, 512, buf); head += 512; }
    done = true;
    for (int i = 0; i < 3; i++) pthread_join(readers[i], NULL);
    CHECK(!torn && heard, "%d torn frames", (int)torn);
    printf("  race: %lld frames written, %lld read by three threads, %d torn\n", (long long)head, (long long)heard, (int)torn);
    UInt64 t0 = mach_absolute_time(); for (int i = 0; i < 20000; i++) io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, head - 4096, 512, buf);
    mach_timebase_info_data_t tb; mach_timebase_info(&tb); printf("  reading 512 frames: %.2f µs\n", (double)(mach_absolute_time() - t0) * tb.numer / tb.denom / 20000 / 1000);
    CHECK(stop(mic) && stop(feed), "stop");
}

static void check_clock(void) {
    mach_timebase_info_data_t tb; mach_timebase_info(&tb); double ticks = 1e9 * tb.denom / tb.numer / 48000;
    UInt64 before = mach_absolute_time(); CHECK(start(feed) && start(mic), "start"); UInt64 after = mach_absolute_time();
    Float64 s, s0, last = 0; UInt64 h, h0, seed, seed0; D->GetZeroTimeStamp(drv, mic, 1, &s0, &h0, &seed0);
    CHECK(s0 == 0 && h0 >= before && h0 <= after, "the timeline starts at zero at the moment of the start");
    double worst = 0; int periods = 0, polls = 0;
    while (periods < 8) {
        AudioObjectID d = polls++ & 1 ? mic : feed; OSStatus e = D->GetZeroTimeStamp(drv, d, 1, &s, &h, &seed); UInt64 now = mach_absolute_time();
        CHECK(!e && seed == seed0 && fmod(s, PERIOD) == 0 && s >= last && s <= last + PERIOD && h <= now && (double)(now - h) < (PERIOD + 48) * ticks, "zero stamp %f", s);
        double error = fabs((double)(h - h0) - s * ticks); if (error > worst) worst = error;
        if (s > last) { periods++; last = s; }
        usleep(3000);
    }
    CHECK(worst <= 1, "the zero stamp drifted by %f ticks", worst);
    printf("  clock: %d periods, %d polls, deviation at most %.3f ticks (%.1f ns)\n", periods, polls, worst, worst * tb.numer / tb.denom);
    CHECK(stop(mic) && stop(feed), "stop");
}

static int run(const char *path) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, (CFIndex)strlen(path), true);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url); CHECK(plugin != NULL, "the bundle did not open: %s", path); if (!plugin) return 1;
    CFErrorRef error = NULL; CHECK(CFBundleLoadExecutableAndReturnError(CFPlugInGetBundle(plugin), &error), "the code did not load"); if (error) { CFShow(error); return 1; }
    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    CHECK(factories && CFArrayGetCount(factories) == 1, "one factory"); if (!factories || !CFArrayGetCount(factories)) return 1;
    CFUUIDRef factory = CFArrayGetValueAtIndex(factories, 0); void *(*create)(CFAllocatorRef, CFUUIDRef) = CFBundleGetFunctionPointerForName(CFPlugInGetBundle(plugin), CFSTR("Hitpad_Create"));
    CHECK(create && !create(NULL, IUnknownUUID) && !create(NULL, NULL), "another plug-in type");
    IUnknownVTbl **unknown = CFPlugInInstanceCreate(NULL, factory, kAudioServerPlugInTypeUUID); CHECK(unknown != NULL, "object created"); if (!unknown) return 1;
    void *same = NULL, *junk = &junk;
    CHECK(!(*unknown)->QueryInterface(unknown, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), (LPVOID *)&drv) && drv, "driver interface"); if (!drv) return 1;
    CHECK(!D->QueryInterface(drv, CFUUIDGetUUIDBytes(IUnknownUUID), &same) && same == drv, "IUnknown");
    CHECK(D->QueryInterface(drv, CFUUIDGetUUIDBytes(factory), &junk) == E_NOINTERFACE && !junk, "another interface");
    CHECK(D->AddRef(drv) == 3 && D->Release(drv) == 2 && D->Release(drv) == 1, "reference count");
    AudioServerPlugInDriverInterface *stray = NULL; CHECK(D->Initialize(&stray, &host) == kAudioHardwareBadObjectError && !D->Initialize(drv, &host), "Initialize");
    puts("properties"); int objects = walk(kAudioObjectPlugInObject, 0); CHECK(objects == 5, "%d objects, expected 5", objects); check_values();
    printf("  %d objects, %zu properties in the table, %zu scopes\n", objects, COUNT(props), COUNT(scopes));
    puts("sound"); check_audio(); check_race(); puts("clock"); check_clock();
    CHECK(!storage_calls, "the storage of the host is not touched");
    printf("%s: %d checks, %d failures\n", failures ? "FAILED" : "PASSED", checks, failures);
    return failures != 0;
}

#ifdef INSIDE_HOST
// Built as a library: the check runs inside another process that has loaded it.
__attribute__((constructor)) static void enter(void) { exit(run(getenv("HITPAD_BUNDLE"))); }
#else
int main(int argc, char **argv) { if (argc != 2) { fprintf(stderr, "a path to Hitpad.driver is needed\n"); return 2; } return run(argv[1]); }
#endif
