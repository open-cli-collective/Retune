#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>

static int dimension(CFDictionaryRef properties, CFStringRef key) {
    CFNumberRef number = CFDictionaryGetValue(properties, key);
    int value = 0;
    if (!number || CFGetTypeID(number) != CFNumberGetTypeID() ||
        !CFNumberGetValue(number, kCFNumberIntType, &value))
        return 0;
    return value;
}

// All input and output storage belongs to the caller for this synchronous call.
// ImageIO applies orientation and can downsample directly during JPEG decode.
size_t retune_jpeg_preview(const UInt8 *bytes, size_t length, int edge,
                           UInt8 *output, size_t capacity) {
    size_t written = 0;
    CFDataRef data = CFDataCreateWithBytesNoCopy(NULL, bytes, length, kCFAllocatorNull);
    if (!data) return 0;
    CGImageSourceRef source = CGImageSourceCreateWithData(data, NULL);
    CFRelease(data);
    if (!source) return 0;

    CFDictionaryRef props = NULL, options = NULL;
    CFNumberRef size = NULL;
    CGImageRef image = NULL;
    CFMutableDataRef buffer = NULL;
    CGImageDestinationRef dest = NULL;
    CFStringRef type = CGImageSourceGetType(source);
    if (!type || !CFEqual(type, CFSTR("public.jpeg")) || CGImageSourceGetCount(source) != 1)
        goto done;
    props = CGImageSourceCopyPropertiesAtIndex(source, 0, NULL);
    if (!props) goto done;
    int w = dimension(props, kCGImagePropertyPixelWidth);
    int h = dimension(props, kCGImagePropertyPixelHeight);
    if (w < edge || h < edge || w > 8192 || h > 8192 || w * h > 24000000)
        goto done;

    size = CFNumberCreate(NULL, kCFNumberIntType, &edge);
    if (!size) goto done;
    const void *keys[] = {kCGImageSourceCreateThumbnailFromImageAlways,
                          kCGImageSourceCreateThumbnailWithTransform,
                          kCGImageSourceThumbnailMaxPixelSize};
    const void *values[] = {kCFBooleanTrue, kCFBooleanTrue, size};
    options = CFDictionaryCreate(NULL, keys, values, 3, &kCFTypeDictionaryKeyCallBacks,
                                 &kCFTypeDictionaryValueCallBacks);
    if (!options) goto done;
    image = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
    if (!image || CGImageGetWidth(image) > (size_t)edge || CGImageGetHeight(image) > (size_t)edge)
        goto done;
    buffer = CFDataCreateMutable(NULL, 0);
    if (!buffer) goto done;
    dest = CGImageDestinationCreateWithData(buffer, CFSTR("public.jpeg"), 1, NULL);
    if (!dest) goto done;
    CGImageDestinationAddImage(dest, image, NULL);
    if (!CGImageDestinationFinalize(dest)) goto done;
    size_t count = CFDataGetLength(buffer);
    if (count <= capacity && count < length) {
        CFDataGetBytes(buffer, CFRangeMake(0, count), output);
        written = count;
    }
done:
    if (dest) CFRelease(dest);
    if (buffer) CFRelease(buffer);
    if (image) CGImageRelease(image);
    if (options) CFRelease(options);
    if (size) CFRelease(size);
    if (props) CFRelease(props);
    CFRelease(source);
    return written;
}
