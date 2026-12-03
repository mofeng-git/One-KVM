// SPDX-License-Identifier: MIT
//
// Allwinner VE encoder backend for one-kvm hwcodec (A733 / ve2).
//
// Uses the libvencoder API and the parameter setup of the vendor's A733 demo.
//
// Only built for aarch64 (guarded by ONE_KVM_ALLWINNER_VENC in build.rs).

#include <cstdint>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>
#include <string>
#include <unistd.h>

#include "vencoder.h"
#include "memoryAdapter.h"
#include "sc_interface.h"

extern "C" {
#include <libavcodec/avcodec.h>
}

extern "C" {

typedef void (*AwEncodeCallback)(const uint8_t *data, int len, int64_t pts,
                                 int key, const void *obj);
typedef void (*AwPacketCallback)(void *packet, const uint8_t *data, int len,
                                 int64_t pts, int key, const void *obj);

#define AW_VENC_MAGIC 0x41575645u /* "AWVE" */

struct AwVenc {
	uint32_t magic;
	VideoEncoder *enc;
	struct ScMemOpsS *memops;
	int codec; /* VENC_CODEC_TYPE: 0 = H264, 3 = H265 */
	int width;
	int height;
	int stride;
	int aligned_h;
	int fps;
	int kbs;
	int gop;
	int offset[8];
	int length;
	AwEncodeCallback callback;
	/* Set for the duration of one packet-mode encode call. */
	AwPacketCallback packet_callback;
	const void *cur_obj;
	uint8_t header[2048];
	int header_len;
	int header_sent;
	int force_key;
	int64_t frame_index;
	char err[256];
};

static thread_local std::string g_aw_last_error;

static void aw_set_error(AwVenc *e, const char *msg)
{
	g_aw_last_error = msg;
	if (e)
		snprintf(e->err, sizeof(e->err), "%s", msg);
}

static inline void aw_set_words(VideoEncoder *enc, VENC_INDEXTYPE idx,
				const unsigned int *w, int n)
{
	unsigned int buf[16];

	if (n > 16)
		n = 16;
	memset(buf, 0, sizeof(buf));
	memcpy(buf, w, n * sizeof(unsigned int));
	VideoEncSetParameter(enc, idx, buf);
}

/*
 * H.265 needs the whole VencH265Param re-sent to change rate control;
 * VENC_IndexParamBitrate (0x0) is H.264-only on this lib. "bps" is the unit
 * the struct documents and the only one that moves the output size.
 */
static void aw_set_h265_param(AwVenc *e, int bps, int intra, int gop)
{
	VencH265Param hp;

	memset(&hp, 0, sizeof(hp));
	hp.idr_period = intra;
	hp.sProfileLevel.nProfile = VENC_H265ProfileMain;
	hp.sProfileLevel.nLevel = VENC_H265Level51;
	hp.sQPRange.nMaxqp = 50;
	hp.sQPRange.nMinqp = 10;
	hp.sQPRange.nMaxPqp = 50;
	hp.sQPRange.nMinPqp = 10;
	hp.nFramerate = e->fps;
	hp.nSrcFramerate = 0;
	hp.nBitrate = bps;
	hp.nIntraPeriod = intra;
	hp.nGopSize = gop;
	hp.nQPInit = 30;
	hp.sRcParam.eRcMode = AW_CBR;
	hp.sRcParam.uStatTime = 1;
	VideoEncSetParameter(e->enc, VENC_IndexParamH265Param, &hp);
}

extern "C" void *aw_venc_new(const char *name, int width, int height,
			     int fps, int gop, int kbps, int *linesize,
			     int *offset, int *length,
			     AwEncodeCallback callback);

void *aw_venc_new(const char *name, int width, int height, int fps, int gop,
		  int kbps, int *linesize, int *offset, int *length,
		  AwEncodeCallback callback)
{
	if (!name || width <= 0 || height <= 0 || (width & 1) || (height & 1) ||
	    height > INT_MAX - 31 || (int64_t)width * ((height + 31) & ~31) > INT_MAX / 2) {
		aw_set_error(NULL, "bad arguments");
		return NULL;
	}

	AwVenc *e = new (std::nothrow) AwVenc();
	if (!e) {
		aw_set_error(NULL, "out of memory");
		return NULL;
	}
	memset(e, 0, sizeof(*e));
	e->magic = AW_VENC_MAGIC;
	e->width = width;
	e->height = height;
	e->stride = width;
	e->aligned_h = (height + 31) & ~31;
	e->fps = fps > 0 ? fps : 30;
	e->kbs = kbps > 0 ? kbps : 4000;
	e->gop = gop > 0 ? gop : 30;
	e->callback = callback;
	e->codec = strstr(name, "h265") || strstr(name, "hevc") ?
			   VENC_CODEC_H265 : VENC_CODEC_H264;

	e->memops = MemAdapterGetOpsS();
	if (!e->memops) {
		aw_set_error(e, "MemAdapterGetOpsS failed");
		delete e;
		return NULL;
	}
	if (CdcMemOpen(e->memops) != 0) {
		aw_set_error(e, "CdcMemOpen failed");
		delete e;
		return NULL;
	}

	e->enc = VideoEncCreate((VENC_CODEC_TYPE)e->codec);
	if (!e->enc) {
		aw_set_error(e, "VideoEncCreate failed");
		CdcMemClose(e->memops);
		delete e;
		return NULL;
	}

	/* All parameters must be set before VideoEncInit (demo order). */
	{
		unsigned int proc[] = { 1, (unsigned int)e->fps, 1000, 1000 };
		aw_set_words(e->enc, VENC_IndexParamProcSet, proc, 4);
	}
	{
		unsigned int prod[] = { 0, 0, 0, 0, (unsigned int)e->kbs,
					(unsigned int)e->fps,
					(unsigned int)e->fps, 1 };
		aw_set_words(e->enc, VENC_IndexParamProductCase, prod, 8);
	}
	{
		unsigned int night = 0;
		VideoEncSetParameter(e->enc, VENC_IndexParamIsNightCaseFlag, &night);
	}
	{
		int sensor = 0;
		VideoEncSetParameter(e->enc,
				     (VENC_INDEXTYPE)VENC_IndexParamSensorType,
				     &sensor);
	}
	{
		int vbv = 2 * 1024 * 1024;
		VideoEncSetParameter(e->enc, VENC_IndexParamSetVbvSize, &vbv);
	}
	if (e->codec == VENC_CODEC_H264) {
		VencH264Param hp;
		memset(&hp, 0, sizeof(hp));
		hp.sProfileLevel.nProfile = VENC_H264ProfileHigh;
		hp.sProfileLevel.nLevel = VENC_H264Level51;
		hp.bEntropyCodingCABAC = 1;
		hp.sQPRange.nMaxqp = 50;
		hp.sQPRange.nMinqp = 10;
		hp.sQPRange.nMaxPqp = 50;
		hp.sQPRange.nMinPqp = 10;
		hp.sQPRange.nQpInit = 30;
		hp.sQPRange.bEnMbQpLimit = 0;
		hp.nFramerate = e->fps;
		hp.nSrcFramerate = 0;
		hp.nBitrate = e->kbs;
		hp.nMaxKeyInterval = e->gop;
		hp.nCodingMode = (VENC_CODING_MODE)0;
		hp.sRcParam.eRcMode = AW_CBR;
		VideoEncSetParameter(e->enc, VENC_IndexParamH264Param, &hp);
	} else {
		aw_set_h265_param(e, e->kbs * 1000, e->gop, e->gop);
	}
	{
		unsigned int proc2[] = { 1, 3 };
		aw_set_words(e->enc, VENC_IndexParamProcSet, proc2, 2);
	}
	{
		unsigned int sig[] = { 5, 0, 1, 1 };
		aw_set_words(e->enc, VENC_IndexParamH264VideoSignal, sig, 4);
	}

	VencBaseConfig base;
	memset(&base, 0, sizeof(base));
	base.bEncH264Nalu = 0;
	base.nInputWidth = width;
	base.nInputHeight = height;
	base.nStride = e->stride;
	base.nDstWidth = width;
	base.nDstHeight = height;
	/*
	 * Callers hand us NV12 (Y + interleaved U,V), which is exactly what
	 * Allwinner calls YUV420SP. (YVU420SP is NV21 and swaps red/blue.)
	 */
	base.eInputFormat = VENC_PIXEL_YUV420SP;
	base.memops = e->memops;

	if (VideoEncInit(e->enc, &base) != 0) {
		aw_set_error(e, "VideoEncInit failed");
		VideoEncDestroy(e->enc);
		CdcMemClose(e->memops);
		delete e;
		return NULL;
	}

	VideoEncoderSetFreq(e->enc, 624);

	/* The real rate-control switch (bps, after init). */
	{
		int bps = e->kbs * 1000;
		VideoEncSetParameter(e->enc, VENC_IndexParamBitrate, &bps);
	}

	/* Fetch VPS/SPS/PPS once; emitted before the first frame. */
	{
		VencHeaderData hd;
		memset(&hd, 0, sizeof(hd));
		if (VideoEncGetParameter(e->enc,
					 e->codec == VENC_CODEC_H265 ?
					 VENC_IndexParamH265Header :
					 VENC_IndexParamH264SPSPPS, &hd) == 0 &&
		    hd.pBuffer && hd.nLength) {
			int n = hd.nLength > (int)sizeof(e->header) ?
				(int)sizeof(e->header) : (int)hd.nLength;
			memcpy(e->header, hd.pBuffer, n);
			e->header_len = n;
		}
	}

	VencAllocateBufferParam bp;
	memset(&bp, 0, sizeof(bp));
	bp.nBufferNum = 2;
	bp.nSizeY = e->stride * e->aligned_h;
	bp.nSizeC = e->stride * e->aligned_h / 2;
	if (AllocInputBuffer(e->enc, &bp) != 0) {
		aw_set_error(e, "AllocInputBuffer failed");
		VideoEncUnInit(e->enc);
		VideoEncDestroy(e->enc);
		CdcMemClose(e->memops);
		delete e;
		return NULL;
	}

	/* NV12 layout handed to the caller: Y then interleaved UV. */
	if (linesize) {
		linesize[0] = e->stride;
		linesize[1] = e->stride;
		for (int i = 2; i < 8; i++)
			linesize[i] = 0;
	}
	/*
	 * Advertise the packed NV12 layout the pipeline produces (w*h*3/2).
	 * The hardware input buffer itself is allocated with the 32-row aligned
	 * height, but our copy code only fills w*h luma / w*h/2 chroma.
	 */
	if (offset) {
		offset[0] = 0;
		offset[1] = e->stride * e->height;
		for (int i = 2; i < 8; i++)
			offset[i] = 0;
	}
	/* Keep our own copy: encode_internal reads the plane offsets from here. */
	e->offset[0] = 0;
	e->offset[1] = e->stride * e->height;
	for (int i = 2; i < 8; i++)
		e->offset[i] = 0;
	e->length = e->stride * e->height + e->stride * e->height / 2;
	if (length)
		*length = e->length;

	return e;
}

/*
 * Emit one output chunk. In packet mode an AVPacket owns the copy so the Rust
 * side can wrap it in Bytes and release it through ffmpeg_ram_free_packet().
 */
/* Annex-B scan: is this access unit an IDR/IRAP (key frame)? */
static int aw_is_keyframe(const uint8_t *d, int len, int codec)
{
	for (int i = 0; i + 3 < len; i++) {
		int sc = 0;

		if (d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1)
			sc = 3;
		else if (i + 4 < len && d[i] == 0 && d[i + 1] == 0 &&
			 d[i + 2] == 0 && d[i + 3] == 1)
			sc = 4;
		if (!sc)
			continue;

		if (i + sc >= len)
			break;
		if (codec == VENC_CODEC_H265) {
			int t = (d[i + sc] >> 1) & 0x3f;

			/* BLA_W_LP..CRA_NUT are all random access points. */
			if (t >= 16 && t <= 21)
				return 1;
		} else if ((d[i + sc] & 0x1f) == 5) {
			return 1;
		}
		i += sc - 1;
	}
	return 0;
}

static void aw_emit(AwVenc *e, const uint8_t *data, int len, int64_t pts,
		    int key)
{
	if (len <= 0)
		return;

	if (e->packet_callback) {
		AVPacket *pkt = av_packet_alloc();
		if (!pkt)
			return;
		if (av_new_packet(pkt, len) < 0) {
			av_packet_free(&pkt);
			return;
		}
		memcpy(pkt->data, data, len);
		pkt->pts = pts;
		pkt->dts = pts;
		if (key)
			pkt->flags |= AV_PKT_FLAG_KEY;
		e->packet_callback(pkt, pkt->data, len, pts, key, e->cur_obj);
		return;
	}

	if (e->callback)
		e->callback(data, len, pts, key, e->cur_obj);
}

static int aw_encode_internal(AwVenc *e, const uint8_t *data, int len,
			      int64_t ms)
{
	if (!e || e->magic != AW_VENC_MAGIC || !data || len < e->length)
		return -1;

	/* A keyframe request must reach the encoder before this frame is sent. */
	if (e->force_key) {
		int force = 1;
		VideoEncSetParameter(e->enc, VENC_IndexParamForceKeyFrame, &force);
		e->force_key = 0;
	}

	VencInputBuffer in;
	memset(&in, 0, sizeof(in));
	if (GetOneAllocInputBuffer(e->enc, &in) != 0) {
		aw_set_error(e, "GetOneAllocInputBuffer failed");
		return -1;
	}

	const int y_size = e->offset[1];
	memcpy(in.pAddrVirY, data, y_size);
	memcpy(in.pAddrVirC, data + y_size, y_size / 2);

	in.nPts = (int64_t)(ms > 0 ? ms : e->frame_index * 1000 / e->fps);
	/* Flush the CPU cache so the VE's DMA reads the freshly written pixels. */
	FlushCacheAllocInputBuffer(e->enc, &in);
	{
		int tries = 0;
		while (AddOneInputBuffer(e->enc, &in) != 0) {
			if (++tries > 400) {
				aw_set_error(e, "AddOneInputBuffer kept failing");
				ReturnOneAllocInputBuffer(e->enc, &in);
				return -1;
			}
			usleep(500);
		}
	}

	int ret = VideoEncodeOneFrame(e->enc);
	if (ret != 0) {
		aw_set_error(e, "VideoEncodeOneFrame failed");
		ReturnOneAllocInputBuffer(e->enc, &in);
		return -1;
	}

	while (AlreadyUsedInputBuffer(e->enc, &in))
		usleep(500);
	ReturnOneAllocInputBuffer(e->enc, &in);

	int pending = ValidBitstreamFrameNum(e->enc);
	while (pending-- > 0) {
		VencOutputBuffer out;
		memset(&out, 0, sizeof(out));
		if (GetOneBitstreamFrame(e->enc, &out) != 0)
			break;

		// Merge the fragments so a split NAL stays within one access unit.
		const uint8_t *parts[] = {out.pData0, out.pData1, out.pData2};
		const unsigned sizes[] = {out.nSize0, out.nSize1, out.nSize2};
		const int header_len = e->header_sent ? 0 : e->header_len;
		size_t payload_len = 0;
		bool valid = true;
		for (int part = 0; part < 3; part++) {
			if (sizes[part] && !parts[part])
				valid = false;
			payload_len += sizes[part];
		}
		if (valid && payload_len != 0 && payload_len <= (size_t)(INT_MAX - header_len)) {
			if (header_len == 0 && sizes[0] == payload_len) {
				aw_emit(e, parts[0], sizes[0], out.nPts,
					aw_is_keyframe(parts[0], sizes[0], e->codec));
			} else if (auto *merged = static_cast<uint8_t *>(malloc(header_len + payload_len))) {
				memcpy(merged, e->header, header_len);
				size_t offset = header_len;
				for (int part = 0; part < 3; part++) {
					if (sizes[part]) {
						memcpy(merged + offset, parts[part], sizes[part]);
						offset += sizes[part];
					}
				}
				aw_emit(e, merged, offset, out.nPts,
					aw_is_keyframe(merged, offset, e->codec));
				e->header_sent = 1;
				free(merged);
			}
		}

		FreeOneBitStreamFrame(e->enc, &out);
	}

	e->frame_index++;
	return 0;
}

int aw_venc_encode(void *opaque, const uint8_t *data, int len,
		   const void *obj, int64_t ms)
{
	AwVenc *e = (AwVenc *)opaque;

	if (!e || e->magic != AW_VENC_MAGIC)
		return -1;
	e->packet_callback = NULL;
	e->cur_obj = obj;
	return aw_encode_internal(e, data, len, ms);
}

int aw_venc_encode_packet(void *opaque, const uint8_t *data, int len,
			  const void *obj, int64_t ms, AwPacketCallback cb)
{
	AwVenc *e = (AwVenc *)opaque;

	if (!e || e->magic != AW_VENC_MAGIC || !cb)
		return -1;
	e->packet_callback = cb;
	e->cur_obj = obj;
	int ret = aw_encode_internal(e, data, len, ms);
	e->packet_callback = NULL;
	return ret;
}

int aw_venc_set_bitrate(void *opaque, int kbs)
{
	AwVenc *e = (AwVenc *)opaque;
	int bps;

	if (!e || e->magic != AW_VENC_MAGIC || kbs <= 0)
		return -1;
	bps = kbs * 1000;
	e->kbs = kbs;
	if (e->codec == VENC_CODEC_H264)
		return VideoEncSetParameter(e->enc, VENC_IndexParamBitrate,
					    &bps) == 0 ? 0 : -1;
	aw_set_h265_param(e, bps, e->gop, e->gop);
	return 0;
}

void aw_venc_request_keyframe(void *opaque)
{
	AwVenc *e = (AwVenc *)opaque;

	if (e && e->magic == AW_VENC_MAGIC)
		e->force_key = 1;
}

void aw_venc_free(void *opaque)
{
	AwVenc *e = (AwVenc *)opaque;

	if (!e || e->magic != AW_VENC_MAGIC)
		return;
	e->magic = 0;
	ReleaseAllocInputBuffer(e->enc);
	VideoEncUnInit(e->enc);
	VideoEncDestroy(e->enc);
	if (e->memops)
		CdcMemClose(e->memops);
	delete e;
}

const char *aw_venc_last_error(void)
{
	return g_aw_last_error.c_str();
}

} // extern "C"
